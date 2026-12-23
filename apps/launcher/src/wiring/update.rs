//! Updates: what the channel offers, and getting it (launcher.md §7).
//!
//! The launcher asks when it starts and when the user wants to know. What is newer is installed on
//! the way to a server, because a start is the only moment that uses it, or from Home.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};
use std::{fs, io};

use semver::Version;
use sixm_layers::cef::{self, CefStatus};
use sixm_layers::manifest::{Accepted, Artifact, Request, TRUST_ANCHORS, TrustAnchor};
use sixm_layers::process::{ProcessProbe, require_closed};
use sixm_layers::shadow::CLIENT_DLL;
use sixm_layers::update::{
    Body, Present, Step, UpdateSource, download, fetch_manifest, plan_update,
};
use sixm_layers::{
    Channel, Download, Error, FileDigest, InstallPlan, Installed, LayerProfile, Manifest,
    ModsFolders, install,
};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

use super::Shell;
use crate::ui::{App, Notice};

/// How long the server may say nothing, in every step (launcher.md §7.3).
const PATIENCE: Duration = Duration::from_secs(10);

/// Where updates come from.
pub(super) struct Updates {
    pub source: Box<dyn UpdateSource + Send + Sync>,
    pub anchors: Vec<TrustAnchor>,
    /// One at a time: they write the same files.
    pub turn: Mutex<()>,
}

impl Updates {
    /// The server that this launcher was built for. A build of a developer has none.
    pub fn of_this_build() -> Option<Arc<Self>> {
        let source = Http::new(option_env!("SIXM_UPDATE_URL")?);
        Some(Arc::new(Self {
            source: Box::new(source),
            anchors: TRUST_ANCHORS.to_vec(),
            turn: Mutex::default(),
        }))
    }
}

/// The files of the channels below an address.
struct Http {
    agent: Agent,
    address: &'static str,
}

impl Http {
    fn new(address: &'static str) -> Self {
        // The system decides which certificates are good, as for its browser.
        let tls = TlsConfig::builder()
            .root_certs(RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(ring())
            .build();
        // None for the whole file: a slow line gets there too.
        let config = Agent::config_builder()
            .https_only(true)
            .tls_config(tls)
            .timeout_resolve(Some(PATIENCE))
            .timeout_connect(Some(PATIENCE))
            .timeout_recv_response(Some(PATIENCE))
            .timeout_per_read(Some(PATIENCE))
            .build();
        Self {
            agent: config.new_agent(),
            address: address.trim_end_matches('/'),
        }
    }
}

impl UpdateSource for Http {
    fn open(&self, channel: Channel, name: &str) -> io::Result<Body> {
        let channel = match channel {
            Channel::Stable => "stable",
            Channel::Beta => "beta",
        };
        let url = format!("{}/channels/{channel}/{name}", self.address);
        let answer = self.agent.get(&url).call();
        let body = answer.map_err(ureq::Error::into_io)?.into_body();
        Ok(Body {
            length: body.content_length(),
            reader: Box::new(body.into_reader()),
        })
    }
}

/// The provider that the workspace uses. It is deprecated for its lack of post-quantum key exchange,
/// and nothing here is a secret: what counts is the signature of the manifest.
#[allow(deprecated)]
fn ring() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Something is on its way.
pub(super) struct Heard {
    /// What the user reads.
    pub name: String,
    /// From 0 to 1.
    pub done: f32,
}

/// What an update did, also when it did not get to the end.
#[derive(Default)]
pub(super) struct Done {
    offer: Option<(Version, Accepted)>,
    client: Option<Installed>,
    cef: Option<Version>,
}

/// Everything an update needs, on another thread.
pub(super) struct Update {
    updates: Arc<Updates>,
    pub channel: Channel,
    last: Option<Accepted>,
    probe: Arc<dyn ProcessProbe + Send + Sync>,
    profile: &'static LayerProfile,
    root: PathBuf,
    folders: ModsFolders,
    data: PathBuf,
    cef: Option<Version>,
}

impl Update {
    /// Renews what is old. Everything that worked is in `done`.
    pub fn run(&self, done: &mut Done, heard: &Sender<Heard>) -> Result<(), Error> {
        // It guards no value that a panic could have broken.
        let _turn = (self.updates.turn.lock()).unwrap_or_else(PoisonError::into_inner);
        require_closed(&*self.probe, self.profile, &self.root)?;
        let own = own();
        let (manifest, accepted) = fetch(&self.updates, self.channel, self.last)?;
        done.offer = Some((manifest.client.version.clone(), accepted));
        manifest.client_for(&own)?;

        let bundles = self.data.join("cef");
        let broken = CefStatus::read(&self.data);
        let is_whole = |it: &&Version| broken.is_none() && cef::is_whole(&bundles, it);
        let present = Present {
            client: FileDigest::of_file(&self.folders.install.join(CLIENT_DLL)).ok(),
            cef: self.cef.as_ref().filter(is_whole).cloned(),
            needs_cef: self.cef.is_some() || broken.is_some(),
        };
        for step in plan_update(&present, &manifest, &own) {
            match (step, &manifest.cef) {
                (Step::Client, _) => {
                    let client = &manifest.client;
                    let name = format!("SixM {}", client.version);
                    let download = Download {
                        path: self.get(client, name, heard)?,
                        version: client.version.clone(),
                        sha256: client.sha256,
                    };
                    let installed = install::install(&InstallPlan::new(&self.folders), &download);
                    forget(&download.path);
                    done.client = Some(installed?);
                }
                (Step::Cef, Some(cef)) => {
                    let name = format!("SixM pages {}", cef.version);
                    let archive = self.get(cef, name, heard)?;
                    let installed = cef::install(&archive, cef, &own, &bundles);
                    forget(&archive);
                    installed?;
                    done.cef = Some(cef.version.clone());
                    CefStatus::clear(&self.data)?;
                }
                // It was refused above.
                (Step::Launcher, _) | (Step::Cef, None) => {}
            }
        }
        Ok(())
    }

    fn get(
        &self,
        artifact: &Artifact,
        name: String,
        heard: &Sender<Heard>,
    ) -> Result<PathBuf, Error> {
        // Nobody listens any more when the user turned back.
        let mut progress = |bytes: u64| {
            let done = bytes as f32 / artifact.size.max(1) as f32;
            let name = name.clone();
            heard.send(Heard { name, done }).is_ok()
        };
        let into = self.data.join("updates");
        let source = &*self.updates.source;
        download(source, self.channel, artifact.into(), &into, &mut progress)
    }
}

/// The download was copied to its place. Another one would replace what is left of it.
fn forget(path: &Path) {
    if let Err(error) = fs::remove_file(path) {
        tracing::warn!(%error, path = %path.display(), "a download stays");
    }
}

fn own() -> Version {
    let version = env!("CARGO_PKG_VERSION").parse();
    version.expect("the version of a package")
}

fn fetch(
    updates: &Updates,
    channel: Channel,
    last: Option<Accepted>,
) -> Result<(Manifest, Accepted), Error> {
    let request = Request {
        channel,
        own: &own(),
        now: SystemTime::now(),
        last,
    };
    fetch_manifest(&*updates.source, &updates.anchors, &request)
}

impl Shell {
    pub(super) fn listen_to_updates(self: &Rc<Self>, app: &App) {
        app.set_can_update(self.places.updates.is_some());
        let shell = Rc::clone(self);
        app.on_look_for_updates(move || shell.look_for_updates(true));
        let shell = Rc::clone(self);
        app.on_update(move || shell.update());
    }

    /// At the start of the launcher.
    pub(super) fn start_updates(self: &Rc<Self>) {
        let version = self.state().settings.cef.version.parse::<Version>().ok();
        if version.is_some() {
            let bundles = self.places.data.join("cef");
            self.work(
                move || cef::remove_others(&bundles, version.as_ref()),
                |_, ()| {},
            );
        }
        if self.state().settings.updates.auto_check_on_start {
            self.look_for_updates(false);
        }
    }

    /// Asks the server what there is. Only somebody who asked hears that it did not answer.
    pub(super) fn look_for_updates(self: &Rc<Self>, is_asked: bool) {
        let Some(updates) = self.places.updates.clone() else {
            return;
        };
        let (channel, last) = self.channel();
        self.wait(|it| it.updates = true);
        self.work(
            move || fetch(&updates, channel, last),
            move |shell, offer| {
                shell.wait(|it| it.updates = false);
                let (manifest, accepted) = match offer {
                    Ok(offer) => offer,
                    Err(error) if is_asked => return shell.failed(&error),
                    Err(error) => return tracing::warn!(%error, "no news about updates"),
                };
                if shell.accept(channel, manifest.client.version, accepted) && is_asked {
                    let is_new = {
                        let known = &shell.state().known;
                        known.client.is_none() || known.offered != known.client
                    };
                    shell.app().set_notice(if is_new {
                        Notice::UpdateThere
                    } else {
                        Notice::UpToDate
                    });
                }
            },
        );
    }

    /// Installs what is new, without a trip.
    fn update(self: &Rc<Self>) {
        let Some(update) = self.next_update() else {
            return;
        };
        if self.state().known.arriving.is_some() {
            return;
        }
        self.show_versions(|it| it.arriving = Some(0));
        let mut done = Done::default();
        self.work_reporting(
            move |heard| (update.run(&mut done, heard), done, update.channel),
            |shell, heard: Heard| {
                shell.show_versions(|it| it.arriving = Some((heard.done * 100.0) as u8));
                true
            },
            |shell, (result, done, channel)| {
                shell.show_versions(|it| it.arriving = None);
                shell.updated(channel, done);
                match result {
                    Ok(()) => shell.app().set_notice(Notice::Updated),
                    Err(error) => shell.failed(&error),
                }
            },
        );
    }

    /// `None` without a server or a layer.
    pub(super) fn next_update(&self) -> Option<Update> {
        let updates = self.places.updates.clone()?;
        let (profile, root, folders) = self.in_use()?;
        let (channel, last) = self.channel();
        Some(Update {
            updates,
            channel,
            last,
            probe: self.places.probe.clone(),
            profile,
            root,
            folders,
            data: self.places.data.clone(),
            cef: self.state().settings.cef.version.parse().ok(),
        })
    }

    fn channel(&self) -> (Channel, Option<Accepted>) {
        let settings = &self.state().settings;
        let channel = settings.channel;
        (channel, settings.updates.last(channel))
    }

    /// Remembers a manifest, and whether it is about the channel that the user is on.
    fn accept(&self, channel: Channel, client: Version, accepted: Accepted) -> bool {
        let now = OffsetDateTime::now_utc().format(&Rfc3339);
        self.change(|it| {
            it.updates
                .accept(channel, accepted, now.unwrap_or_default());
        });
        // The user may have switched while the server was asked.
        let is_current = self.state().settings.channel == channel;
        if is_current {
            self.show_versions(|it| it.offered = Some(client.to_string()));
        }
        is_current
    }

    /// Remembers what an update did.
    pub(super) fn updated(self: &Rc<Self>, channel: Channel, done: Done) {
        if let Some((client, accepted)) = done.offer {
            self.accept(channel, client, accepted);
        }
        if let Some(client) = done.client {
            tracing::info!(version = %client.version, path = %client.path.display(), "installed");
            self.change(|it| {
                it.install.client_version = client.version.to_string();
                it.install.client_sha256 = client.sha256.to_string();
            });
            self.show_versions(|it| it.client = Some(client.version.to_string()));
            self.look_at_copies();
        }
        if let Some(version) = done.cef {
            self.change(|it| {
                it.cef.installed = true;
                it.cef.version = version.to_string();
            });
        }
    }
}
