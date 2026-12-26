//! Updates: what the channel offers, and getting it (launcher.md §7).
//!
//! The launcher asks when it starts and when the user wants to know. What is newer is installed on
//! the way to a server, because a start is the only moment that uses it, or from Home.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};
use std::{env, fs, io};

use semver::Version;
use sixm_layers::cef::{self, CefStatus};
use sixm_layers::manifest::{
    Accepted, ClientFile, ManifestError, PengvinClient, PlatformFile, Request, TRUST_ANCHORS,
    TrustAnchor,
};
use sixm_layers::package::{self, Package};
use sixm_layers::process::{ProcessProbe, require_closed};
use sixm_layers::update::{
    Body, Present, Remote, Step, UpdateSource, download, fetch_manifest, plan_update,
};
use sixm_layers::{
    Channel, ClientFiles, Download, Error, FileDigest, InstallPlan, Installed, LayerProfile,
    Manifest, ModsFolders, install,
};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

use super::Shell;
use crate::ui::{App, Ask, Notice, Problem, Question};
use crate::update_apply::{Swap, kept_by_another, take_reason};

/// How long the server may say nothing, in every step (launcher.md §7.3).
const PATIENCE: Duration = Duration::from_secs(10);

/// What this launcher was built for, as the manifest calls it.
pub(super) const TARGET: &str = env!("SIXM_TARGET");
/// How a download of the browser bundle is named, before its version.
pub(super) const PAGES: &str = "SixM pages ";

/// Where updates come from.
pub(super) struct Updates {
    pub source: Box<dyn UpdateSource + Send + Sync>,
    pub anchors: Vec<TrustAnchor>,
    /// What the computer has, as [`env::consts::ARCH`] names it.
    pub processor: &'static str,
    /// One at a time: they write the same files.
    pub turn: Mutex<()>,
    /// Sees to it that this launcher is replaced once it has ended.
    pub begin: fn(&Swap) -> io::Result<()>,
}

impl Updates {
    /// The server that this launcher was built for. A build of a developer has none.
    pub fn of_this_build() -> Option<Arc<Self>> {
        let source = Http::new(option_env!("SIXM_UPDATE_URL")?);
        Some(Arc::new(Self {
            source: Box::new(source),
            anchors: TRUST_ANCHORS.to_vec(),
            processor: env::consts::ARCH,
            turn: Mutex::default(),
            begin: Swap::begin,
        }))
    }

    /// Waits until no other update runs. It guards no value that a panic could have broken.
    fn turn(&self) -> MutexGuard<'_, ()> {
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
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
        let body = answer.map_err(into_io)?.into_body();
        Ok(Body {
            length: body.content_length(),
            reader: Box::new(body.into_reader()),
        })
    }
}

/// Tells a file that is not there from a server that does not answer.
fn into_io(error: ureq::Error) -> io::Error {
    match error {
        ureq::Error::StatusCode(404) => io::Error::new(io::ErrorKind::NotFound, error),
        error => error.into_io(),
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

/// What an accepted manifest means for this launcher.
struct Offer {
    accepted: Accepted,
    /// None when the channel has no client for the layer in use.
    client: Option<Version>,
    /// The oldest launcher that can start that client, if this one is older.
    launcher: Option<Version>,
}

impl Offer {
    fn new(manifest: &Manifest, accepted: Accepted, files: ClientFiles) -> Self {
        let needed = &manifest.launcher.min_version;
        Self {
            accepted,
            client: match files {
                ClientFiles::Dll => Some(manifest.client.version.clone()),
                ClientFiles::Pengvin => manifest.pengvin.as_ref().map(|it| it.version.clone()),
            },
            launcher: (own() < *needed).then(|| needed.clone()),
        }
    }
}

/// What an update did, also when it did not get to the end.
#[derive(Default)]
pub(super) struct Done {
    offer: Option<Offer>,
    client: Option<Installed>,
    pub cef: Option<Version>,
    /// The channel has a bundle that is wanted and not there.
    pub pages_due: bool,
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
    /// Whether to get the browser bundle or leave it, or `None` to renew what is there.
    pub pages: Option<bool>,
}

impl Update {
    /// Whether the client in use has a browser bundle: there is none for PengVIn or under Proton.
    pub fn takes_bundle(&self) -> bool {
        self.folders.client == ClientFiles::Dll && self.profile.start.script.is_none()
    }

    /// The bundle, if it is there with all its files and no client has found it broken.
    fn bundle(&self) -> Option<Version> {
        let is_sound = CefStatus::read(&self.data).is_none();
        let bundles = self.data.join("cef");
        let whole = |it: &Version| is_sound && cef::is_whole(&bundles, it);
        self.cef.clone().filter(whole)
    }

    pub fn has_bundle(&self) -> bool {
        self.bundle().is_some()
    }

    /// Renews what is old. Everything that worked is in `done`.
    pub fn run(&self, done: &mut Done, heard: &Sender<Heard>) -> Result<(), Error> {
        let _turn = self.updates.turn();
        require_closed(&*self.probe, self.profile, &self.root)?;
        let files = self.folders.client;
        // Before anything is downloaded for it.
        if files == ClientFiles::Pengvin {
            package::require_processor(self.updates.processor)?;
        }
        let own = own();
        let (manifest, accepted) = fetch(&self.updates, &self.data, self.channel, self.last)?;
        done.offer = Some(Offer::new(&manifest, accepted, files));
        manifest.client_for(&own)?;
        let pengvin = match files {
            ClientFiles::Dll => None,
            ClientFiles::Pengvin => {
                Some(manifest.pengvin.as_ref().ok_or(Error::NoClientInChannel)?)
            }
        };

        let bundles = self.data.join("cef");
        let is_there = || self.cef.is_some() || CefStatus::read(&self.data).is_some();
        let library = self.folders.library();
        let present = Present {
            files,
            client: match pengvin {
                None => FileDigest::of_file(&library).ok(),
                // The three count as one, so the library stands for them only when all are there.
                Some(it) => package::is_current(
                    &self.folders,
                    &it.version,
                    it.library.sha256,
                    it.helper.sha256,
                )
                .then_some(it.library.sha256),
            },
            cef: self.bundle(),
            // The bundle of the manifest is the one of the Windows client.
            needs_cef: self.takes_bundle() && self.pages.unwrap_or_else(is_there),
        };
        let steps = plan_update(&present, &manifest, &own);
        done.pages_due = steps.contains(&Step::Cef);
        for step in steps {
            match (step, &manifest.cef) {
                (Step::Client, _) if pengvin.is_some() => {
                    done.client = pengvin
                        .map(|it| self.install_package(it, heard))
                        .transpose()?;
                }
                (Step::Client, _) => {
                    let client = &manifest.client;
                    let name = format!("SixM {}", client.version);
                    let download = Download {
                        path: self.get(client.into(), name, heard)?,
                        version: client.version.clone(),
                        sha256: client.sha256,
                    };
                    let installed = install::install(&InstallPlan::new(&self.folders), &download);
                    forget(&download.path);
                    done.client = Some(installed?);
                }
                (Step::Cef, Some(cef)) => {
                    let name = format!("{PAGES}{}", cef.version);
                    let archive = self.get(cef.into(), name.clone(), heard)?;
                    // Some seconds for so large a bundle, so the trip says what it is busy with.
                    let name = format!("{name}, unpacking");
                    let _ = heard.send(Heard { name, done: 1.0 });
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

    /// The three files of PengVIn's client, all downloaded before one is replaced.
    fn install_package(
        &self,
        client: &PengvinClient,
        heard: &Sender<Heard>,
    ) -> Result<Installed, Error> {
        let get = |file: &ClientFile| {
            let name = format!("SixM {}", client.version);
            Ok::<_, Error>(Download {
                path: self.get(file.into(), name, heard)?,
                version: client.version.clone(),
                sha256: file.sha256,
            })
        };
        let package = Package {
            library: get(&client.library)?,
            helper: get(&client.helper)?,
            manifest: get(&client.manifest)?,
        };
        let installed = package::install(&self.folders, &package);
        for file in [&package.library, &package.helper, &package.manifest] {
            forget(&file.path);
        }
        installed
    }

    fn get(
        &self,
        remote: Remote<'_>,
        name: String,
        heard: &Sender<Heard>,
    ) -> Result<PathBuf, Error> {
        get(&self.updates, &self.data, self.channel, remote, name, heard)
    }
}

/// Downloads a file of the manifest into the folder for updates, and says how far it is.
fn get(
    updates: &Updates,
    data: &Path,
    channel: Channel,
    remote: Remote<'_>,
    name: String,
    heard: &Sender<Heard>,
) -> Result<PathBuf, Error> {
    // Nobody listens any more when the user turned back.
    let mut progress = |bytes: u64| {
        let done = bytes as f32 / remote.size.max(1) as f32;
        let name = name.clone();
        heard.send(Heard { name, done }).is_ok()
    };
    let into = data.join("updates");
    download(&*updates.source, channel, remote, &into, &mut progress)
}

/// Gets the launcher that the manifest wants, and has it put in the place of this one. The user
/// goes on to `link` with the new one.
fn replace_launcher(
    updates: &Updates,
    data: &Path,
    (channel, last): (Channel, Option<Accepted>),
    (program, link): (PathBuf, Option<String>),
    heard: &Sender<Heard>,
) -> Result<(), Error> {
    let (manifest, _) = fetch(updates, data, channel, last)?;
    let launcher = manifest.launcher;
    // The archive of Linux is for the first install: what replaces a launcher is the program.
    let is_ours = |it: &&PlatformFile| it.target == TARGET && !it.file.ends_with(".tar.gz");
    let Some(file) = launcher.platform.iter().find(is_ours) else {
        return Err(ManifestError::LauncherTooOld(launcher.min_version).into());
    };
    let name = "SixM Launcher".to_owned();
    let staged = get(updates, data, channel, file.into(), name, heard)?;
    let swap = Swap {
        pid: std::process::id(),
        staged,
        sha256: file.sha256,
        target: program,
        link,
    };
    tracing::info!(target = %swap.target.display(), "a new launcher takes over");
    Ok((updates.begin)(&swap)?)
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
    data: &Path,
    channel: Channel,
    last: Option<Accepted>,
) -> Result<(Manifest, Accepted), Error> {
    let request = Request {
        channel,
        own: &own(),
        now: SystemTime::now(),
        last,
    };
    let revoked = data.join("revoked-release-keys");
    fetch_manifest(&*updates.source, &updates.anchors, &revoked, &request)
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
        if let Some(reason) = take_reason(&self.places.data.join("updates")) {
            self.trouble(Problem::LauncherStays, "", reason);
        }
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
        let data = self.places.data.clone();
        let files = self.in_use().map(|it| it.2.client).unwrap_or_default();
        self.wait(|it| it.updates = true);
        self.work(
            move || fetch(&updates, &data, channel, last),
            move |shell, offer| {
                shell.wait(|it| it.updates = false);
                let (manifest, accepted) = match offer {
                    Ok(offer) => offer,
                    Err(error) if is_asked => return shell.failed(&error),
                    Err(error) => return tracing::warn!(%error, "no news about updates"),
                };
                if shell.accept(channel, Offer::new(&manifest, accepted, files)) && is_asked {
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
        let (is_busy, is_too_old) = {
            let known = &self.state().known;
            let is_busy = known.arriving.or(known.launcher_arriving).is_some();
            (is_busy, known.needed_launcher.is_some())
        };
        if is_busy {
            return;
        }
        // Also without a layer: the launcher is renewed by itself.
        if is_too_old {
            return self.ask_for_launcher("");
        }
        if self.refuses_without_prefix() {
            return;
        }
        let Some(update) = self.next_update() else {
            return;
        };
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

    /// The launcher ends for it, so the user has to agree. `address` is where they were about to go.
    pub(super) fn ask_for_launcher(&self, address: &str) {
        self.app().set_ask(Ask {
            question: Question::Launcher,
            subject: address.into(),
        });
    }

    pub(super) fn renew_launcher(self: &Rc<Self>, address: &str) {
        let Some(updates) = self.places.updates.clone() else {
            return;
        };
        // Without it there is nothing to replace.
        let Some(program) = self.places.program.clone() else {
            return;
        };
        // Before anything is downloaded for it.
        if let Some(why) = kept_by_another(&program, &self.places.data) {
            return self.trouble(Problem::LauncherStays, "", why);
        }
        let layer = self.in_use();
        let probe = self.places.probe.clone();
        let data = self.places.data.clone();
        let channel = self.channel();
        self.show_versions(|it| it.launcher_arriving = Some(0));
        let link = (!address.is_empty()).then(|| format!("sixm://{address}"));
        let job = move |heard: &Sender<Heard>| -> Result<(), Error> {
            let _turn = updates.turn();
            if let Some((profile, root, _)) = &layer {
                match require_closed(&*probe, profile, root) {
                    // Where nobody can tell which programs run, a launcher still replaces itself.
                    Err(Error::Processes(error)) if error.kind() == io::ErrorKind::Unsupported => {}
                    checked => checked?,
                }
            }
            replace_launcher(&updates, &data, channel, (program, link), heard)
        };
        self.work_reporting(
            job,
            |shell, heard: Heard| {
                shell.show_versions(|it| {
                    it.launcher_arriving = Some((heard.done * 100.0) as u8);
                });
                true
            },
            |shell, done| {
                shell.show_versions(|it| it.launcher_arriving = None);
                let ended = match done {
                    // What replaces this launcher waits for its end.
                    Ok(()) => slint::quit_event_loop(),
                    Err(Error::Manifest(ManifestError::LauncherTooOld(needed))) => {
                        let needed = needed.to_string();
                        return shell.trouble(Problem::LauncherTooOld, "", needed);
                    }
                    Err(error) => return shell.failed(&error),
                };
                if let Err(error) = ended {
                    tracing::warn!(%error, "the launcher does not end for the new one");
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
            pages: None,
        })
    }

    fn channel(&self) -> (Channel, Option<Accepted>) {
        let settings = &self.state().settings;
        let channel = settings.channel;
        (channel, settings.updates.last(channel))
    }

    /// Remembers a manifest, and whether it is about the channel that the user is on.
    fn accept(&self, channel: Channel, offer: Offer) -> bool {
        let now = OffsetDateTime::now_utc().format(&Rfc3339);
        self.change(|it| {
            it.updates
                .accept(channel, offer.accepted, now.unwrap_or_default());
        });
        // The user may have switched while the server was asked.
        let is_current = self.state().settings.channel == channel;
        if is_current {
            self.show_versions(|it| {
                it.offered = offer.client.map(|it| it.to_string());
                it.needed_launcher = offer.launcher.map(|it| it.to_string());
            });
        }
        is_current
    }

    /// Remembers what an update did.
    pub(super) fn updated(self: &Rc<Self>, channel: Channel, done: Done) {
        if let Some(offer) = done.offer {
            self.accept(channel, offer);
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
