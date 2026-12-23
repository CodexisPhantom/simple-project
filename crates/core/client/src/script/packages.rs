//! From what the server announces to scripts that run: which package of which resource, and when
//! (scripting.md §4.6).

use std::collections::BTreeMap;

use sixm_proto::{AdvertisedResource, ControlMessage};
use sixm_resources::{Backend, ClientPackage, Fetched, ResourceName, ResourceState};
use sixm_scripting::LuaHost;
use sixm_security::ResourceId;
use tokio::sync::mpsc;

/// How many pages of advertisements may wait for the network. A server sends all it has at join.
const PAGES: usize = 1024;
/// How many results may wait for the next frame.
const RESULTS: usize = 64;

/// What the game thread keeps of a transfer: its end of both channels.
pub struct PackageFeed {
    adverts: mpsc::Sender<AdvertisedResource>,
    fetched: mpsc::Receiver<Fetched>,
}

/// What [`fetch`](sixm_resources::fetch) gets on the network runtime.
pub struct FetchEnd {
    /// What the server advertises.
    pub adverts: mpsc::Receiver<AdvertisedResource>,
    /// Where its results go.
    pub fetched: mpsc::Sender<Fetched>,
}

/// The channels between the scripts and the transfers of one session.
pub fn package_feed() -> (PackageFeed, FetchEnd) {
    let (to_fetch, adverts) = mpsc::channel(PAGES);
    let (to_game, fetched) = mpsc::channel(RESULTS);
    let game = PackageFeed {
        adverts: to_fetch,
        fetched,
    };
    let network = FetchEnd {
        adverts,
        fetched: to_game,
    };
    (game, network)
}

/// The resources of one server. One runs here while it runs there and its package is complete.
pub(super) struct Packages {
    feed: PackageFeed,
    /// What the server runs, by its number for it.
    served: BTreeMap<u32, ResourceName>,
    /// The newest complete package of each.
    ready: BTreeMap<ResourceName, ClientPackage>,
    running: BTreeMap<ResourceName, ResourceId>,
    /// What the server has to be told.
    pub outgoing: Vec<ControlMessage>,
}

impl Packages {
    pub fn new(feed: PackageFeed) -> Self {
        Self {
            feed,
            served: BTreeMap::new(),
            ready: BTreeMap::new(),
            running: BTreeMap::new(),
            outgoing: Vec::new(),
        }
    }

    pub fn running(&self, name: &str) -> Option<ResourceId> {
        let mut running = self.running.iter();
        running.find_map(|(it, id)| (it.as_str() == name).then_some(*id))
    }

    pub fn hear(&mut self, host: &mut LuaHost, message: &ControlMessage) {
        match message {
            ControlMessage::ResourceAdvertisement(page) => {
                if let Ok(name) = ResourceName::parse(&page.name) {
                    self.forget_older(host, &name, page);
                }
                if self.feed.adverts.try_send((**page).clone()).is_err() {
                    tracing::error!(resource = ?page.name, "nobody gets the packages of the server");
                }
            }
            ControlMessage::ResourceStarted { resource, name } => {
                let Ok(name) = ResourceName::parse(name) else {
                    return;
                };
                self.start(host, &name);
                self.served.insert(*resource, name);
            }
            ControlMessage::ResourceStopped { resource } => {
                if let Some(name) = self.served.remove(resource) {
                    self.stop(host, &name);
                }
            }
            _ => {}
        }
    }

    /// Starts what became complete since the last frame. What a package depends on comes before it.
    pub fn take_ready(&mut self, host: &mut LuaHost) {
        while let Ok(fetched) = self.feed.fetched.try_recv() {
            match fetched {
                Fetched::Tell(message) => self.outgoing.push(message),
                Fetched::Failed(failure) => {
                    tracing::warn!(resource = failure.resource, "{failure}");
                }
                Fetched::Ready(package) => {
                    let name = package.package.manifest.name.clone();
                    self.stop(host, &name);
                    self.ready.insert(name.clone(), package);
                    if self.served.values().any(|it| *it == name) {
                        self.start(host, &name);
                    }
                }
            }
        }
    }

    /// The server has another package now, so the old one is not to run, whatever comes first: the
    /// news that the resource started, or the new package.
    fn forget_older(&mut self, host: &mut LuaHost, name: &ResourceName, page: &AdvertisedResource) {
        let ready = self.ready.get(name);
        if ready.is_some_and(|it| it.package.digest != page.package_digest) {
            self.ready.remove(name);
            self.stop(host, name);
        }
    }

    fn start(&mut self, host: &mut LuaHost, name: &ResourceName) {
        // It comes back here once it is complete.
        let Some(ready) = self.ready.get(name) else {
            return;
        };
        if self.running.contains_key(name) {
            return;
        }
        let capabilities = ready.capabilities.clone();
        Backend::note(host, name, &ResourceState::Starting);
        let state = match Backend::start(host, &ready.package, capabilities) {
            Ok(id) => {
                tracing::info!(%name, tier = ?ready.tier, "client scripts started");
                self.running.insert(name.clone(), id);
                ResourceState::Started
            }
            Err(why) => {
                tracing::error!(%name, "client scripts do not start: {why}");
                ResourceState::Failed(why)
            }
        };
        Backend::note(host, name, &state);
    }

    fn stop(&mut self, host: &mut LuaHost, name: &ResourceName) {
        let Some(id) = self.running.remove(name) else {
            return;
        };
        Backend::note(host, name, &ResourceState::Stopping);
        Backend::stop(host, id);
        Backend::note(host, name, &ResourceState::Stopped);
        tracing::info!(%name, "client scripts stopped");
    }
}
