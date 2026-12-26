//! From what the server announces to scripts that run: which package of which resource, and when
//! (scripting.md §4.6).

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use sixm_net::ConnectionLike;
use sixm_proto::{AdvertisedResource, ControlMessage};
use sixm_resources::{
    Backend, Cache, ClientPackage, Failure, Fetched, ResourceName, ResourcePackage, ResourceState,
    Session,
};
use sixm_scripting::{Compiled, LuaHost};
use sixm_security::{ResourceId, Side};
use sixm_telemetry::Clock;
use tokio::sync::mpsc;

/// How many pages of advertisements may wait for the network. A server sends all it has at join.
const PAGES: usize = 1024;
/// How many results may wait for the next frame.
const RESULTS: usize = 64;
/// Once the starts of one frame took this long, the next waits for the next frame. With the one
/// that ran over it the frame stays within the limit of the client, 1 ms.
const START_TIME_US: i64 = 500;

/// A result of a transfer, as the game thread takes it.
enum Arrived {
    Tell(ControlMessage),
    Failed(Failure),
    Ready(Package),
}

/// A package with all the work done that needs no game.
struct Package {
    client: ClientPackage,
    compiled: Result<Compiled, String>,
}

impl Arrived {
    /// Reads, checks and compiles the scripts of a package that is complete.
    fn prepare(fetched: Fetched) -> Self {
        match fetched {
            Fetched::Tell(message) => Self::Tell(message),
            Fetched::Failed(failure) => Self::Failed(failure),
            Fetched::Ready(client) => Self::Ready(Package {
                compiled: Compiled::of(&client.package, Side::Client),
                client,
            }),
        }
    }
}

/// What the game thread keeps of a transfer: its end of both channels.
pub struct PackageFeed {
    adverts: mpsc::Sender<AdvertisedResource>,
    fetched: mpsc::Receiver<Arrived>,
}

/// The end of the transfers, on the network runtime.
pub struct FetchEnd {
    adverts: mpsc::Receiver<AdvertisedResource>,
    fetched: mpsc::Sender<Arrived>,
}

impl FetchEnd {
    /// Gets the packages of the server as [`sixm_resources::fetch`] does, and compiles the client
    /// scripts of each before the game gets it. To be spawned on the network runtime.
    pub async fn fetch<C: ConnectionLike>(
        self,
        conn: C,
        session: Session,
        cache: Arc<Mutex<Cache>>,
    ) {
        let Self {
            adverts,
            fetched: game,
        } = self;
        let (out, mut fetched) = mpsc::channel(RESULTS);
        // One after the other, so that they arrive in the order they became ready.
        let compile = async move {
            while let Some(next) = fetched.recv().await {
                let arrived = tokio::task::spawn_blocking(move || Arrived::prepare(next)).await;
                let Ok(arrived) = arrived else {
                    tracing::error!("a package was not compiled");
                    continue;
                };
                // Nobody listens any more, which also ends the transfers.
                if game.send(arrived).await.is_err() {
                    break;
                }
            }
        };
        tokio::join!(
            sixm_resources::fetch(conn, session, cache, adverts, out),
            compile
        );
    }
}

#[cfg(unix)]
impl FetchEnd {
    /// For transfers that another program runs: gives the pages of advertisements to hand to it, and
    /// compiles the packages that come back through `ready`, as [`fetch`](Self::fetch) does.
    pub(crate) fn relay(
        self,
        mut ready: mpsc::Receiver<ClientPackage>,
    ) -> mpsc::Receiver<AdvertisedResource> {
        let Self { adverts, fetched } = self;
        tokio::spawn(async move {
            while let Some(package) = ready.recv().await {
                let prepare = move || Arrived::prepare(Fetched::Ready(package));
                let Ok(arrived) = tokio::task::spawn_blocking(prepare).await else {
                    tracing::error!("a package was not compiled");
                    continue;
                };
                if fetched.send(arrived).await.is_err() {
                    break;
                }
            }
        });
        adverts
    }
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

/// The packages of the resources that run, for whoever serves their pages, from any thread.
#[derive(Clone, Default)]
pub struct PageFiles(Arc<Mutex<BTreeMap<String, Arc<ResourcePackage>>>>);

impl PageFiles {
    /// A file of the package of `resource`, as it was verified. It is read from disk, so this is no
    /// call for the thread of the game.
    pub fn read(&self, resource: &str, path: &str) -> Option<Vec<u8>> {
        // Not while the file is read: the game thread changes the list.
        let package = Arc::clone(self.lock().get(resource)?);
        let read = package.read(path)?;
        read.inspect_err(|error| tracing::warn!(resource, path, %error, "a file is not served"))
            .ok()
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, Arc<ResourcePackage>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The resources of one server. One runs here while it runs there and its package is complete.
pub(super) struct Packages {
    feed: PackageFeed,
    /// What the server runs, by its number for it.
    served: BTreeMap<u32, ResourceName>,
    /// The newest complete package of each.
    ready: BTreeMap<ResourceName, Package>,
    /// Those that are to start, in order.
    to_start: VecDeque<ResourceName>,
    /// Messages for scripts that came while one was still to start.
    held: Vec<ControlMessage>,
    running: BTreeMap<ResourceName, ResourceId>,
    /// Those of them, for their pages.
    files: PageFiles,
    /// What the server has to be told.
    pub outgoing: Vec<ControlMessage>,
}

impl Packages {
    pub fn new(feed: PackageFeed, files: PageFiles) -> Self {
        Self {
            feed,
            served: BTreeMap::new(),
            ready: BTreeMap::new(),
            to_start: VecDeque::new(),
            held: Vec::new(),
            running: BTreeMap::new(),
            files,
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
                // Without its package it comes back here once that is complete.
                if self.ready.contains_key(&name) {
                    self.to_start.push_back(name.clone());
                }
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

    /// Keeps `message` for later while a resource is still to start: what it sends to one would
    /// find nobody. `false` when the host can hear it now. Which resources the server runs it hears
    /// at once: a script that starts asks for that already, also when its package was there first.
    pub fn holds(&mut self, message: &ControlMessage) -> bool {
        let is_news_of_resources = matches!(
            message,
            ControlMessage::ResourceStarted { .. } | ControlMessage::ResourceStopped { .. }
        );
        let is_waiting = !self.to_start.is_empty() && !is_news_of_resources;
        if is_waiting {
            self.held.push(message.clone());
        }
        is_waiting
    }

    /// Takes what became complete since the last frame, and starts what is to start, in order, for
    /// [`START_TIME_US`] and at least one. What a package depends on comes before it.
    pub fn take_ready(&mut self, host: &mut LuaHost, clock: &dyn Clock) {
        while let Ok(arrived) = self.feed.fetched.try_recv() {
            match arrived {
                Arrived::Tell(message) => self.outgoing.push(message),
                Arrived::Failed(failure) => {
                    tracing::warn!(resource = failure.resource, "{failure}");
                }
                Arrived::Ready(package) => {
                    let name = package.client.package.manifest.name.clone();
                    self.stop(host, &name);
                    self.ready.insert(name.clone(), package);
                    if self.served.values().any(|it| *it == name) {
                        self.to_start.push_back(name);
                    }
                }
            }
        }
        let began = clock.monotonic_us().0;
        while let Some(name) = self.to_start.pop_front() {
            // The server may have stopped it while it waited.
            if self.served.values().any(|it| *it == name) {
                self.start(host, &name);
            }
            if clock.monotonic_us().0 - began >= START_TIME_US {
                break;
            }
        }
        if self.to_start.is_empty() {
            for message in self.held.drain(..) {
                host.hear(&message);
            }
        }
    }

    /// The server has another package now, so the old one is not to run, whatever comes first: the
    /// news that the resource started, or the new package.
    fn forget_older(&mut self, host: &mut LuaHost, name: &ResourceName, page: &AdvertisedResource) {
        let ready = self.ready.get(name);
        if ready.is_some_and(|it| it.client.package.digest != page.package_digest) {
            self.ready.remove(name);
            self.stop(host, name);
        }
    }

    fn start(&mut self, host: &mut LuaHost, name: &ResourceName) {
        // The server may have another version by now, which comes later.
        let Some(Package { client, compiled }) = self.ready.get(name) else {
            return;
        };
        if self.running.contains_key(name) {
            return;
        }
        let capabilities = client.capabilities.clone();
        let package = Arc::clone(&client.package);
        Backend::note(host, name, &ResourceState::Starting);
        let started = compiled
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|compiled| host.start_compiled(&client.package, compiled, capabilities));
        let state = match started {
            Ok(id) => {
                tracing::info!(%name, tier = ?client.tier, "client scripts started");
                self.running.insert(name.clone(), id);
                self.files.lock().insert(name.as_str().to_owned(), package);
                ResourceState::Started
            }
            Err(why) => {
                tracing::error!(%name, "client scripts do not start: {why}");
                ResourceState::Failed(why)
            }
        };
        Backend::note(host, name, &state);
    }

    /// Stops everything, as at the end of a session.
    pub fn stop_all(&mut self, host: &mut LuaHost) {
        self.to_start.clear();
        while let Some(name) = self.running.keys().next().cloned() {
            self.stop(host, &name);
        }
    }

    fn stop(&mut self, host: &mut LuaHost, name: &ResourceName) {
        let Some(id) = self.running.remove(name) else {
            return;
        };
        self.files.lock().remove(name.as_str());
        Backend::note(host, name, &ResourceState::Stopping);
        Backend::stop(host, id);
        Backend::note(host, name, &ResourceState::Stopped);
        tracing::info!(%name, "client scripts stopped");
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI64, Ordering};

    use sixm_game_api::fake::FakeGame;
    use sixm_game_api::{ModelKey, Vec3};
    use sixm_resources::{Config as ResourceConfig, Installed, Tier};
    use sixm_scripting::Config;
    use sixm_security::capability::Grant;
    use sixm_telemetry::MonotonicUs;

    use super::*;
    use crate::script::ClientScripts;

    /// Time goes on by 100 µs each time somebody looks at it, so a frame takes as long as there
    /// is something to measure in it, and every run is the same.
    #[derive(Default)]
    struct Stepping(AtomicI64);

    impl Clock for Stepping {
        fn monotonic_us(&self) -> MonotonicUs {
            MonotonicUs(self.0.fetch_add(100, Ordering::Relaxed))
        }

        fn unix_ms(&self) -> i64 {
            0
        }
    }

    /// The scripts of a client, and the network's end of its transfers.
    struct Client {
        game: Arc<FakeGame>,
        scripts: ClientScripts,
        network: FetchEnd,
        folder: PathBuf,
    }

    impl Client {
        fn new(test: &str) -> Self {
            let clock = Arc::new(Stepping::default());
            let at = Vec3::default();
            let game = Arc::new(FakeGame::new(Arc::clone(&clock) as _, ModelKey(7), at));
            let mut scripts = ClientScripts::new(
                Config::default(),
                Arc::clone(&clock) as _,
                Arc::clone(&game) as _,
            );
            let (feed, network) = package_feed();
            scripts.run_packages_of(feed);
            let folder = format!("sixm-starts-{test}-{}", std::process::id());
            Self {
                game,
                scripts,
                network,
                folder: std::env::temp_dir().join(folder),
            }
        }

        /// A package of this name whose client script is `source` is complete.
        fn arrives(&mut self, name: &str, source: &str) {
            let folder = self.folder.join(name);
            std::fs::create_dir_all(&folder).expect("a folder");
            let manifest = format!(
                "manifest_version = 1\nname = \"{name}\"\nversion = \"1.0.0\"\n\
                 client_scripts = [\"main.lua\"]\n\
                 capabilities = [\"net.trigger\"]\n\
                 [[events]]\nname = \"{name}:ring\"\ndirection = \"server_to_client\"\nrate = 4\n\
                 fields = {{}}\n\
                 [[events]]\nname = \"{name}:answer\"\ndirection = \"client_to_server\"\n\
                 fields = {{}}\n"
            );
            std::fs::write(folder.join("resource.toml"), manifest).expect("written");
            std::fs::write(folder.join("main.lua"), source).expect("written");
            let installed = Installed::read(&folder, &ResourceConfig::default());
            let package = installed.expect("a package").package;
            let ready = Fetched::Ready(ClientPackage {
                package,
                capabilities: [Grant::parse("net.trigger").expect("a right")]
                    .into_iter()
                    .collect(),
                tier: Tier::Server,
            });
            let sent = self.network.fetched.try_send(Arrived::prepare(ready));
            assert!(sent.is_ok(), "room for the package");
        }

        fn server_started(&mut self, resource: u32, name: &str) {
            let name = name.to_owned();
            let message = ControlMessage::ResourceStarted { resource, name };
            self.scripts.hear(&message);
        }

        fn frame(&mut self) {
            self.game.advance();
            self.scripts.tick(None);
        }

        fn said(&mut self, name: &str) -> String {
            let id = self.scripts.running(name).expect("it runs");
            let vm = self.scripts.host().vm(id).expect("a state");
            vm.lua().load("return said").eval().expect("text")
        }
    }

    impl Drop for Client {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    #[test]
    fn many_packages_start_over_several_frames_and_in_order() {
        let mut client = Client::new("many");
        let names: Vec<_> = (0..50).map(|number| format!("r{number:02}")).collect();
        for (resource, name) in (0..).zip(&names) {
            client.server_started(resource, name);
            client.arrives(name, "said = 'started'");
        }
        // Every start takes at least one look at the clock, 100 µs, to find its time over.
        let most = usize::try_from(START_TIME_US / 100).expect("small");
        let (mut running, mut frames) = (0, 0);
        while running < names.len() {
            client.frame();
            frames += 1;
            let is_running = |name: &&String| client.scripts.running(name).is_some();
            let now = names.iter().take_while(is_running).count();
            // Each frame starts the next ones, and none that comes later.
            assert!(now > running, "nothing in frame {frames}");
            assert_eq!(names.iter().filter(is_running).count(), now, "out of order");
            let started = now - running;
            assert!(started <= most, "{started} starts in frame {frames}");
            running = now;
        }
        assert!(frames >= names.len() / most, "all in {frames} frames");
        assert_eq!(client.said("r49"), "started");
    }

    #[test]
    fn a_script_whose_package_was_there_first_reaches_the_server_at_once() {
        let mut client = Client::new("early");
        client.arrives(
            "phone",
            "TriggerServerEvent('phone:answer', {}) said = 'sent'",
        );
        client.frame();
        client.server_started(0, "phone");
        client.frame();
        assert_eq!(client.said("phone"), "sent");
    }

    #[test]
    fn what_comes_for_a_resource_waits_until_it_started_and_a_new_package_replaces_it() {
        let mut client = Client::new("waits");
        let listens = "said = 'nothing'
            RegisterNetEvent('phone:ring')
            AddEventHandler('phone:ring', function() said = 'rung' end)";
        client.arrives("phone", listens);
        client.frame();
        client.server_started(0, "phone");
        // It has not started yet, and the event of the server is already there.
        client.scripts.hear(&ControlMessage::NetEvent {
            resource: 0,
            event: 0,
            // A table of no fields.
            payload: vec![0],
        });
        client.frame();
        client.frame();
        assert_eq!(client.said("phone"), "rung");

        let first = client.scripts.running("phone");
        client.arrives("phone", "said = 'the new one'");
        client.frame();
        assert_ne!(client.scripts.running("phone"), first);
        assert_eq!(client.said("phone"), "the new one");
    }

    #[test]
    fn the_files_of_a_resource_are_served_while_it_runs() {
        let mut client = Client::new("files");
        let files = client.scripts.page_files();
        client.arrives("phone", "said = 'one'");
        client.frame();
        assert_eq!(files.read("phone", "main.lua"), None, "it does not run yet");
        client.server_started(0, "phone");
        client.frame();
        assert_eq!(
            files.read("phone", "main.lua"),
            Some(b"said = 'one'".to_vec())
        );
        assert_eq!(files.read("phone", "other.lua"), None);
        assert_eq!(files.read("radio", "main.lua"), None);
        client
            .scripts
            .hear(&ControlMessage::ResourceStopped { resource: 0 });
        assert_eq!(files.read("phone", "main.lua"), None);
    }
}
