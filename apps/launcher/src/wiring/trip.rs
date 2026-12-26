//! From the Connect button to the server: checks, the start of the layer, and a look at how it goes
//! (launcher.md §9).
//!
//! The launcher only ever ends a process that it started, and only when the user says so.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{env, fs, io};

use sixm_layers::cef::CefStatus;
use sixm_layers::install;
use sixm_layers::manifest::ManifestError;
use sixm_layers::package::{self, SwitchedOn};
use sixm_layers::process::{self, require_closed};
use sixm_layers::proton;
use sixm_layers::saves;
use sixm_layers::shadow;
use sixm_layers::start::{Start, mods_off};
use sixm_layers::status::{self, ServerState, Status, WatchHandle};
use sixm_layers::{
    ClientFiles, ConnectOrigin, ConnectTarget, Error, FileDigest, InstallPlan, Launch,
    LaunchRequest, Outcome, Ticket, handoff, outcome,
};
use sixm_net::identity::{Fingerprint, PinStore, ServerAddress};
use sixm_security::Accounts;
use sixm_security::key::PUBLIC_KEY_LEN;
use sixm_security::services::{ServerInfo, ServicesError, Session};
use slint::TimerMode;

use super::diagnostics::status_file;
use super::layer_log;
use super::update::{Done, Heard, PAGES, Update};
use super::{Shell, connect, error_text};
use crate::screens::{diagnostics, progress};
use crate::ui::{Ask, LayerState, Leg, Notice, Problem, Question, Screen, Trip};

/// How often to look whether the process lives and what the client reported.
const LOOK: Duration = Duration::from_millis(250);
/// Lines of the log of the layer in an explanation.
const LINES: usize = 8;

type Key = [u8; PUBLIC_KEY_LEN];

/// Where the user wants to go, for a second try as well.
#[derive(Clone, Debug)]
pub(super) struct Goal {
    pub target: ConnectTarget,
    pub origin: ConnectOrigin,
    /// The key of a server from the list: nobody else can pass for it.
    key: Option<Key>,
    /// Whether it wants an account, as far as the list says.
    accounts: Option<Accounts>,
    /// What the user knows of and wants to start with anyway.
    pub warned: Vec<Problem>,
    /// What the server said on the way, once it was asked: it is not asked again.
    said: Option<Option<ServerInfo>>,
    /// When the button was pressed.
    pressed: Instant,
}

/// Everything is checked and the launch file is written.
struct Ready {
    command: Command,
    dll_path: PathBuf,
    dll_version: Option<semver::Version>,
    request: LaunchRequest,
    ticket_key: Option<Key>,
    /// What the player hears about their mod, if anything.
    notice: Notice,
}

/// The game, after its start.
pub(super) struct Journey {
    child: Child,
    goal: Goal,
    dll_path: PathBuf,
    dll_version: Option<semver::Version>,
    request: LaunchRequest,
    /// The key of the server that the ticket is for, if there is one.
    ticket_key: Option<Key>,
    reports: Receiver<Status>,
    last: Option<Status>,
    /// The file that takes what the layer prints.
    log: Option<PathBuf>,
    is_measured: bool,
    /// Whether the user has confirmed the key of the server.
    is_trusted: bool,
    /// The report that the ticket is too old, which the launcher answers once.
    expired: Option<u64>,
    _watch: WatchHandle,
}

/// Why a start ends before it began.
enum Stop {
    Said(Problem, String, String),
    Failed(sixm_layers::Error),
    /// The user is not signed in.
    NoAccount,
    NoTicket(ServicesError),
    /// The same for a server that takes guests.
    OnlyAsGuest(ServicesError),
}

impl From<sixm_layers::Error> for Stop {
    fn from(error: sixm_layers::Error) -> Self {
        Self::Failed(error)
    }
}

impl Shell {
    /// Everything that has to be right before the game starts.
    pub(super) fn connect(self: &Rc<Self>, address: &str, origin: ConnectOrigin) {
        let app = self.app();
        let target: ConnectTarget = match address.trim().parse() {
            Ok(target) => target,
            Err(error) => {
                app.set_is_address_wrong(true);
                return self.trouble(Problem::BadAddress, "", error_text(error));
            }
        };
        app.set_is_address_wrong(false);
        let key = self.state().settings.key_of(&target);
        let accounts = key.and_then(|it| self.state().servers.accounts_of(&it));
        self.go(Goal {
            key,
            accounts,
            target,
            origin,
            warned: Vec::new(),
            said: None,
            pressed: Instant::now(),
        });
    }

    /// The same place again, after the user has done something about the trouble.
    pub(super) fn retry(self: &Rc<Self>) {
        let goal = self.state().goal.clone();
        if let Some(goal) = goal {
            self.go(Goal {
                pressed: Instant::now(),
                ..goal
            });
        }
    }

    fn go(self: &Rc<Self>, goal: Goal) {
        let app = self.app();
        // Never a game while its saves are moved.
        if app.get_waits().saves {
            return;
        }
        let layer = app.get_layer();
        match layer.state {
            LayerState::Ready | LayerState::Updated => {}
            LayerState::Unsupported => {
                return self.trouble(Problem::UnsupportedLayer, &layer.name, String::new());
            }
            _ => return self.trouble(Problem::NoLayer, "", layer.root.to_string()),
        }
        if self.refuses_without_prefix() {
            return;
        }
        if !app.get_has_game() {
            return self.trouble(Problem::NoGame, "", String::new());
        }
        // Without services nobody can have an account.
        let is_guest = self.services.is_some() && self.state().session.is_none();
        if goal.accounts == Some(Accounts::Required) && is_guest {
            return self.trouble(Problem::NoAccount, &goal.target.host(), String::new());
        }
        if self.state().journey.is_some() {
            // Never a second game next to the first.
            return app.set_ask(Ask {
                question: Question::Restart,
                subject: goal.target.to_string().into(),
            });
        }
        let trip = {
            let state = &mut *self.state();
            state.goal = Some(goal.clone());
            Trip {
                place: connect::place(&goal.target, &state.settings),
                leg: Leg::Files,
                file: "".into(),
                done: 0.0,
                can_cancel: true,
            }
        };
        app.set_trip(trip);
        app.set_seconds(0);
        app.set_is_travelling(true);
        app.invoke_go(Screen::Progress);
        self.after_the_end_of_the_last(goal);
    }

    /// A start is not to find the last one still running, nor to be ended with it.
    fn after_the_end_of_the_last(self: &Rc<Self>, goal: Goal) {
        if self.ending.try_lock().is_ok_and(|it| it.is_none()) {
            return self.find_prefix(goal);
        }
        let ending = Arc::clone(&self.ending);
        let wanted = goal.clone();
        self.work(
            move || wait_for_end(&ending),
            move |shell, ()| {
                if shell.is_wanted(&wanted) {
                    shell.find_prefix(goal);
                }
            },
        );
    }

    /// A layer under Proton keeps what the client reads in its prefix, which only its script names.
    fn find_prefix(self: &Rc<Self>, goal: Goal) {
        let Some((profile, root, _)) = self.in_use() else {
            return self.renew(goal);
        };
        if profile.start.script.is_none() {
            return self.renew(goal);
        }
        let game = self.state().settings.game.exe.clone();
        let environment = self.places.environment.clone();
        let wanted = goal.clone();
        self.work(
            move || proton::data_dir(profile, &root, &game, &environment),
            move |shell, found| {
                if !shell.is_wanted(&wanted) {
                    return;
                }
                match found {
                    Ok(folder) => {
                        shell.change(|it| it.install.data_folder = folder);
                        shell.renew(goal);
                    }
                    Err(error) => shell.stop(Stop::Failed(error)),
                }
            },
        );
    }

    /// Whether the user has not turned back, and gone somewhere else, in the meantime.
    fn is_wanted(&self, goal: &Goal) -> bool {
        self.app().get_is_travelling()
            && (self.state().goal.as_ref()).is_some_and(|it| it.pressed == goal.pressed)
    }

    /// Gets a client if there is none, and what is newer, before the start. And the browser bundle,
    /// unless the server says that it has no pages (launcher.md §8).
    fn renew(self: &Rc<Self>, goal: Goal) {
        let Some(mut update) = self.next_update() else {
            return self.prepare(goal);
        };
        // Pages are for later when the user wants to start without them.
        if goal.warned.contains(&Problem::NoPages) {
            update.pages = Some(false);
        } else if update.takes_bundle() && !update.has_bundle() {
            return self.ask_for_pages(goal, update);
        }
        self.get_files(goal, update);
    }

    /// Only a clear "no pages" keeps the bundle from being fetched. What is fetched comes from the
    /// signed manifest, whatever the server says.
    fn ask_for_pages(self: &Rc<Self>, mut goal: Goal, mut update: Update) {
        let ask = self.places.ask;
        let wanted = goal.clone();
        self.work(
            move || {
                let said = ask(&goal.target);
                update.pages = Some(said.as_ref().and_then(|it| it.pages) != Some(false));
                goal.said = Some(said);
                (goal, update)
            },
            move |shell, (goal, update)| {
                if shell.is_wanted(&wanted) {
                    shell.get_files(goal, update);
                }
            },
        );
    }

    fn get_files(self: &Rc<Self>, goal: Goal, update: Update) {
        let wants_pages = update.pages == Some(true);
        let is_old = {
            let known = &self.state().known;
            known.client.is_none() || known.offered.is_some() && known.offered != known.client
        };
        if !(wants_pages || is_old) {
            return self.prepare(goal);
        }
        let is_broken = CefStatus::read(&self.places.data).is_some();
        let wanted = goal.clone();
        let mut done = Done::default();
        self.work_reporting(
            move |heard| (update.run(&mut done, heard), done, update.channel),
            move |shell, heard: Heard| {
                let is_wanted = shell.is_wanted(&wanted);
                if is_wanted {
                    let app = shell.app();
                    let mut trip = app.get_trip();
                    (trip.file, trip.done) = (heard.name.into(), heard.done);
                    app.set_trip(trip);
                }
                is_wanted
            },
            move |shell, (result, done, channel)| {
                let is_without_pages = (is_broken || done.pages_due) && done.cef.is_none();
                shell.updated(channel, done);
                if !shell.is_wanted(&goal) {
                    return;
                }
                let app = shell.app();
                let mut trip = app.get_trip();
                (trip.file, trip.done) = ("".into(), 0.0);
                app.set_trip(trip);
                let has_client = shell.state().known.client.is_some();
                match result {
                    Err(error) if !has_client => shell.stop(Stop::Failed(error)),
                    Err(error) if wants_pages && is_without_pages => {
                        let why = error.to_string();
                        shell.stop(Stop::Said(Problem::NoPages, String::new(), why));
                    }
                    // The one that is there may work, and the server says so if it does not.
                    Err(error) => {
                        tracing::warn!(%error, "going on without the update");
                        shell.prepare(goal);
                    }
                    Ok(()) => shell.prepare(goal),
                }
            },
        );
    }

    fn prepare(self: &Rc<Self>, goal: Goal) {
        let Some((profile, root, folders)) = self.in_use() else {
            return self.stop(Stop::Said(Problem::NoLayer, String::new(), String::new()));
        };
        let game = self.state().settings.game.exe.clone();
        let channel = self.state().settings.channel;
        let probe = self.places.probe.clone();
        let environment = self.places.environment.clone();
        let (own, data) = (self.places.data.clone(), self.client_data());
        let session = self.state().session.clone();
        let (ask, has_services) = (self.places.ask, self.services.is_some());
        let store = self.copies_folder();
        // Without an update server, the client can only come with the launcher.
        let program = self.places.program.clone();
        let program =
            program.filter(|_| self.places.updates.is_none() && folders.client == ClientFiles::Dll);
        let wanted = goal.clone();
        let job = move || -> Result<Ready, Stop> {
            if !goal.warned.contains(&Problem::ModsOff)
                && let Some(name) = mods_off(profile, &environment)
            {
                let value = &environment.variables[name];
                return Err(Stop::Said(
                    Problem::ModsOff,
                    name.to_owned(),
                    format!("{name}={value}"),
                ));
            }
            if !game.is_file() {
                return Err(Stop::Said(
                    Problem::NoGame,
                    String::new(),
                    game.display().to_string(),
                ));
            }
            require_closed(&*probe, profile, &root)?;
            if let Some(own) = program.as_deref().and_then(install::beside)
                && FileDigest::of_file(&folders.library()).ok() != Some(own.sha256)
            {
                let installed = install::install(&InstallPlan::new(&folders), &own)?;
                tracing::info!(path = %installed.path.display(), "installed the client beside the launcher");
            }
            // As late as possible: whoever comes after this look gets away with it.
            let copies = shadow::scan(&folders, &[])?;
            if let Some(copy) = shadow::blocking(&copies, &folders) {
                let path = copy.path.display().to_string();
                return Err(Stop::Said(Problem::Shadowed, String::new(), path));
            }
            let mut dll_path = folders.library();
            let Some(copy) = copies.into_iter().find(|it| it.path == dll_path) else {
                let folder = folders.install.display().to_string();
                let file = folders.client.library().to_owned();
                return Err(Stop::Said(Problem::NoClient, file, folder));
            };
            let start = Start::new(profile, &root, &game, &environment)?;
            // The scripts follow links to their folder, and the client names the file from there.
            if start.is_script {
                dll_path = fs::canonicalize(&dll_path).unwrap_or(dll_path);
            }
            if data != own {
                share_settings(&own, &data)?;
            }
            // A mod that the player has off comes on with a start through SixM, and only then.
            let notice = match folders.client {
                ClientFiles::Dll => Notice::None,
                ClientFiles::Pengvin => match package::switch_on(&folders)? {
                    SwitchedOn::Already => Notice::None,
                    SwitchedOn::Now => Notice::ModSwitchedOn,
                    SwitchedOn::ListUnread(_) => Notice::ModListUnread,
                },
            };
            // While nothing runs: what the game may change is copied first.
            let found = saves::find(profile, &root, &game, &environment);
            let kept = found.and_then(|found| {
                let kept = found.map(|it| saves::copy(&it, &store, SystemTime::now()));
                kept.transpose().map(drop)
            });
            if let Err(error) = kept {
                if !goal.warned.contains(&Problem::NoSaves) {
                    let why = error.to_string();
                    return Err(Stop::Said(Problem::NoSaves, String::new(), why));
                }
                tracing::warn!(%error, "starting without a copy of the saves");
            }
            let ticket = match has_services {
                true => way_in(&goal, session, ask)?,
                false => None,
            };
            let launcher = env!("CARGO_PKG_VERSION")
                .parse()
                .expect("the version of a package");
            let now = SystemTime::now();
            let mut request = LaunchRequest::new(goal.target, goal.origin, channel, launcher, now);
            let (ticket_key, ticket) = ticket.unzip();
            request.ticket = ticket;
            let launch = handoff::write_pending(&request, &data.join("launch"))?;
            Ok(Ready {
                command: start.prepare(&status_file(&data), &launch)?,
                dll_path,
                dll_version: copy.version,
                request,
                ticket_key,
                notice,
            })
        };
        self.work(job, |shell, ready| {
            if !shell.is_wanted(&wanted) {
                return;
            }
            match ready {
                Ok(ready) => {
                    // It may have been installed just now.
                    shell.look_at_copies();
                    shell.start(wanted, ready);
                }
                Err(stop) => shell.stop(stop),
            }
        });
    }

    fn start(self: &Rc<Self>, goal: Goal, mut ready: Ready) {
        self.show_leg(Leg::Layer, true);
        if ready.notice != Notice::None {
            self.app().set_notice(ready.notice);
        }
        let command = &mut ready.command;
        command.stdin(Stdio::null());
        let log = layer_log::create(&self.places.data).and_then(|(file, path)| {
            command.stdout(file.try_clone()?).stderr(file);
            Ok(path)
        });
        // Never a reason not to play.
        let log = log
            .inspect_err(|error| {
                tracing::warn!(%error, "no file for what the layer says");
                command.stdout(Stdio::null()).stderr(Stdio::null());
            })
            .ok();
        hide_console(command);
        let (send, reports) = mpsc::channel();
        let sink = move |status| {
            // The window is gone, and with it the interest.
            let _ = send.send(status);
        };
        let child = command.spawn();
        let started = child.and_then(|child| {
            let watch = status::watch(&status_file(&self.client_data()), sink);
            Ok((child, watch.map_err(io::Error::other)?))
        });
        let (child, watch) = match started {
            Ok(started) => started,
            Err(error) => {
                let name = self.app().get_layer().name.to_string();
                let details = format!("{}\n{error}", ready.command.get_program().display());
                return self.stop(Stop::Said(Problem::NotStarted, name, details));
            }
        };
        tracing::info!(pid = child.id(), nonce = %ready.request.nonce, target = %goal.target, "started");
        self.change(|it| it.visit(&goal.target));
        self.state().journey = Some(Journey {
            child,
            goal,
            dll_path: ready.dll_path,
            dll_version: ready.dll_version,
            request: ready.request,
            ticket_key: ready.ticket_key,
            reports,
            last: None,
            log,
            is_measured: false,
            is_trusted: false,
            expired: None,
            _watch: watch,
        });
        self.show_leg(Leg::Client, true);
        let shell = Rc::downgrade(self);
        self.look.start(TimerMode::Repeated, LOOK, move || {
            if let Some(shell) = shell.upgrade() {
                shell.look_at_journey();
            }
        });
    }

    /// One look at the game: what the client says, and whether the process lives.
    pub(super) fn look_at_journey(self: &Rc<Self>) {
        let data = self.client_data();
        let (seen, is_running, status, target, exit) = {
            let state = &mut *self.state();
            let Some(journey) = &mut state.journey else {
                return self.look.stop();
            };
            // First the process, then the file: what it wrote before it ended is there by then.
            let exit = journey.child.try_wait();
            let is_running = matches!(exit, Ok(None));
            if !is_running && let Ok(Some(status)) = status::read(&status_file(&data)) {
                journey.last = Some(status);
            }
            if let Some(status) = journey.reports.try_iter().last() {
                journey.last = Some(status);
            }
            journey.measure();
            if let Some(log) = &journey.log {
                // It may not have been opened; the next look tries again.
                let _ = layer_log::cut(log, layer_log::MAX_BYTES, layer_log::TAIL);
            }
            let status = journey.last.clone();
            (
                journey.outcome(is_running),
                is_running,
                status,
                journey.goal.target.clone(),
                exit.ok().flatten(),
            )
        };
        self.show_versions(|it| it.status = status.clone().or(it.status.take()));
        let is_ours = seen != Outcome::Waiting && seen != Outcome::DidNotLoad;
        let leg = progress::leg(status.as_ref().filter(|_| is_ours));
        if let Some((problem, subject, mut details)) = progress::failure(&seen, &target) {
            let mut problem = problem;
            if problem == Problem::DidNotLoad {
                details = self.why_not_loaded();
                let files = self.in_use().map(|it| it.2.client);
                if files == Some(ClientFiles::Pengvin) {
                    problem = Problem::ModNotLoaded;
                }
            }
            self.state().journey = None;
            return self.stop(Stop::Said(problem, subject, details));
        }
        if is_running {
            match seen {
                Outcome::NewServer { fingerprint } => self.meet(&target, &fingerprint),
                Outcome::TicketExpired => {
                    self.renew_ticket(status.map_or(0, |it| it.written_unix_ms));
                }
                _ => {}
            }
            if self.state().journey.is_none() {
                return;
            }
            return self.show_leg(leg, leg == Leg::Client);
        }
        if self.app().get_ask().question == Question::Trust {
            self.app().set_ask(Ask::default());
        }
        self.state().journey = None;
        // A crash has a code of its own.
        let how = exit.map(|it| it.to_string()).unwrap_or_default();
        if self.app().get_trip().leg == Leg::Arrived || leg == Leg::Arrived {
            tracing::info!(exit = how, "the game has ended");
            return self.arrive_home();
        }
        self.stop(Stop::Said(Problem::Ended, String::new(), how));
    }

    /// The client is at a server for the first time. The list of the services says which key a server
    /// of the list has; for any other the user does.
    fn meet(self: &Rc<Self>, target: &ConnectTarget, fingerprint: &str) {
        let (listed, is_trusted) = {
            let state = self.state();
            let journey = state.journey.as_ref();
            let key = journey.and_then(|it| it.goal.key);
            let listed = key.map(|it| Fingerprint::of_ed25519(&it).to_string());
            (listed, journey.is_some_and(|it| it.is_trusted))
        };
        match listed {
            _ if is_trusted => {}
            None => self.ask_for_trust(target, fingerprint),
            Some(listed) if listed == fingerprint => self.trust(),
            Some(listed) => {
                self.end_journey();
                let keys = format!("{fingerprint}\n{listed}");
                self.stop(Stop::Said(Problem::OtherServer, target.host(), keys));
            }
        }
    }

    /// The client says, in its report of the time `written`, that the ticket got too old on the way. It
    /// waits for the launch file with another one, and gets that once.
    fn renew_ticket(self: &Rc<Self>, written: u64) {
        let (key, mut request) = {
            let state = &mut *self.state();
            let Some(journey) = &mut state.journey else {
                return;
            };
            if journey.expired == Some(written) {
                return;
            }
            let key = journey.ticket_key.filter(|_| journey.expired.is_none());
            journey.expired = Some(written);
            (key, journey.request.clone())
        };
        let Some(key) = key else {
            self.end_journey();
            let why = "The game took too long to reach the server, twice.".to_owned();
            let host = request.target.host();
            return self.stop(Stop::Said(Problem::NoConnection, host, why));
        };
        tracing::info!(nonce = %request.nonce, "the ticket got too old");
        let session = self.state().session.clone();
        let folder = self.client_data().join("launch");
        let nonce = request.nonce;
        let job = move || -> Result<(), Stop> {
            request.created_at = SystemTime::now();
            request.ticket = Some(ticket(session, &key)?);
            handoff::write_pending(&request, &folder)?;
            Ok(())
        };
        self.work(job, move |shell, renewed| {
            let is_same =
                (shell.state().journey.as_ref()).is_some_and(|it| it.request.nonce == nonce);
            if let Err(stop) = renewed
                && is_same
            {
                shell.end_journey();
                shell.stop(stop);
            }
        });
    }

    /// Nobody has confirmed the key of this server yet, and the client waits for that.
    fn ask_for_trust(&self, target: &ConnectTarget, fingerprint: &str) {
        let app = self.app();
        if app.get_ask().question != Question::None {
            return;
        }
        tracing::info!(%target, fingerprint, "a new server");
        // With spaces, so that it fits and can be compared.
        let digits: Vec<char> = fingerprint.chars().collect();
        let key: Vec<String> = digits.chunks(8).map(String::from_iter).collect();
        app.set_ask(Ask {
            question: Question::Trust,
            subject: format!("{target}\n{}", key.join(" ")).into(),
        });
    }

    /// The user trusts the server the client waits for. The client looks into the file.
    pub(super) fn trust(self: &Rc<Self>) {
        let (target, key) = {
            let state = &mut *self.state();
            let Some(journey) = &mut state.journey else {
                return;
            };
            let reason = journey.last.as_ref().and_then(|it| it.last_error.as_ref());
            let Some(key) = reason.and_then(|it| it.fingerprint.clone()) else {
                return;
            };
            journey.is_trusted = true;
            (journey.goal.target.clone(), key)
        };
        if let Err(error) = pin(&self.client_data().join("servers.txt"), &target, &key) {
            tracing::warn!(%error, "the server is not remembered");
            self.end_journey();
            self.stop(Stop::Said(
                Problem::NoConnection,
                target.host(),
                error.to_string(),
            ));
        }
    }

    /// The facts behind "SixM did not load".
    fn why_not_loaded(&self) -> String {
        let mut lines = Vec::new();
        if let Some((profile, _, folders)) = self.in_use() {
            lines.extend(folders.folders.iter().map(|it| it.display().to_string()));
            if folders.client == ClientFiles::Pengvin {
                let launch = self.places.data.join("launch");
                lines.push(launch.display().to_string());
                // A mod that could not read where to go reports without the number of this start.
                let journey = self.state().journey.as_ref().and_then(|it| it.last.clone());
                if let Some(error) = journey.and_then(|it| it.last_error) {
                    lines.push(format!("{}: {}", error.code, error.message));
                }
            }
            if let Some(switch) = &profile.mods.disable_env {
                let value = env::var(&switch.name).unwrap_or_default();
                lines.push(format!("{}={value}", switch.name));
            }
        }
        // What this start printed, or what the layer wrote by itself.
        let printed = self.state().journey.as_ref().and_then(|it| it.log.clone());
        let has_text = |it: &PathBuf| fs::metadata(it).is_ok_and(|it| it.is_file() && it.len() > 0);
        let log = printed.into_iter().chain(self.own_logs()).find(has_text);
        if let Some(text) = log.and_then(|it| fs::read(it).ok()) {
            lines.push(String::new());
            lines.push(diagnostics::tail(&String::from_utf8_lossy(&text), LINES));
        }
        lines.join("\n")
    }

    fn show_leg(&self, leg: Leg, can_cancel: bool) {
        let app = self.app();
        let mut trip = app.get_trip();
        if (trip.leg, trip.can_cancel) != (leg, can_cancel) {
            tracing::info!(?leg, "on the way");
            trip.leg = leg;
            trip.can_cancel = can_cancel;
            app.set_trip(trip);
        }
    }

    /// The end of a trip that did not arrive.
    fn stop(&self, stop: Stop) {
        let (problem, subject, details) = match stop {
            Stop::Said(problem, subject, details) => (problem, subject, details),
            Stop::NoAccount => (Problem::NoAccount, self.goal_host(), String::new()),
            Stop::NoTicket(error) | Stop::OnlyAsGuest(error) if error.is_session_over() => {
                self.session_is_over();
                (Problem::NoAccount, self.goal_host(), String::new())
            }
            Stop::NoTicket(error) => (Problem::NoTicket, self.goal_host(), error.to_string()),
            Stop::OnlyAsGuest(error) => {
                let host = self.goal_host();
                (Problem::OnlyAsGuest, host, error.to_string())
            }
            Stop::Failed(error) => {
                self.arrive_home();
                if let Error::Manifest(ManifestError::LauncherTooOld(_)) = error {
                    let target = self.state().goal.as_ref().map(|it| it.target.to_string());
                    return self.ask_for_launcher(&target.unwrap_or_default());
                }
                self.failed(&error);
                return self.app().set_can_retry(true);
            }
        };
        tracing::warn!(?problem, %subject, %details, "the start ends");
        self.arrive_home();
        if matches!(
            problem,
            Problem::ModsOff | Problem::NoPages | Problem::OnlyAsGuest | Problem::NoSaves
        ) && let Some(goal) = &mut self.state().goal
        {
            goal.warned.push(problem);
        }
        self.trouble(problem, &subject, details);
        self.app().set_can_retry(true);
    }

    fn goal_host(&self) -> String {
        let state = self.state();
        state
            .goal
            .as_ref()
            .map_or_else(String::new, |it| it.target.host())
    }

    fn arrive_home(&self) {
        self.look.stop();
        let app = self.app();
        app.set_is_travelling(false);
        if app.get_screen() == Screen::Progress {
            app.invoke_go(Screen::Home);
        }
    }

    /// The user turns back. A layer that this launcher started ends with it; one that runs the game
    /// already cannot be cancelled any more.
    pub(super) fn turn_back(&self) {
        self.end_journey();
        // Whoever does not want the browser bundle can still play, without the pages.
        let app = self.app();
        if app.get_is_travelling() && app.get_trip().file.starts_with(PAGES) {
            return self.stop(Stop::Said(Problem::NoPages, String::new(), String::new()));
        }
        self.arrive_home();
    }

    /// Ends the game that this launcher started, because the user wants to go somewhere else.
    pub(super) fn restart(self: &Rc<Self>, address: &str) {
        self.end_journey();
        self.arrive_home();
        self.connect(address, ConnectOrigin::Field);
    }

    fn end_journey(&self) {
        let journey = self.state().journey.take();
        let Some(Journey { mut child, .. }) = journey else {
            return;
        };
        tracing::info!(pid = child.id(), "ended by the user");
        // It takes seconds when something does not end by itself, and the window is to answer.
        let end = thread::spawn(move || {
            if let Err(error) = process::end(&mut child) {
                tracing::warn!(%error, "the game does not end");
            }
        });
        // Nobody waits under this lock now: a game runs only after the last end.
        *self.ending.lock().unwrap_or_else(PoisonError::into_inner) = Some(end);
    }
}

/// The thread that ends a start, until somebody has waited for it.
pub(super) type Ending = Arc<Mutex<Option<JoinHandle<()>>>>;

/// Returns once no start is being ended.
pub(super) fn wait_for_end(ending: &Ending) {
    // Held while it waits, so that whoever asks next waits too.
    let mut ending = ending.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(end) = ending.take() {
        // A thread that panicked has said so.
        let _ = end.join();
    }
}

/// The client looks for the settings of the player beside its other files.
fn share_settings(own: &Path, data: &Path) -> sixm_layers::Result<()> {
    let (new, target) = (data.join("config.toml.new"), data.join("config.toml"));
    let copied = fs::create_dir_all(data).and_then(|()| {
        // A leftover, or a link that is not to be followed: the copy goes into a file of its own.
        match fs::remove_file(&new) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        fs::copy(own.join("config.toml"), &new)?;
        // As a whole or not at all, and in the place of a link, not through it.
        fs::rename(&new, &target)
    });
    match copied {
        // Without a file of the player's there is nothing to share.
        Err(source) if source.kind() != io::ErrorKind::NotFound => {
            let path = target;
            Err(sixm_layers::Error::File { path, source })
        }
        _ => Ok(()),
    }
}

/// A ticket and the key of the server it is for, or `None` for a guest. A server that is not on the
/// list says itself what it wants. Nobody vouches for that, and it does no harm: a ticket is worth
/// nothing at another server than the one that made its key.
fn way_in(
    goal: &Goal,
    session: Option<Arc<Mutex<Session>>>,
    ask: fn(&ConnectTarget) -> Option<ServerInfo>,
) -> Result<Option<(Key, Ticket)>, Stop> {
    let said = match goal.accounts {
        Some(_) => None,
        None => goal.said.clone().unwrap_or_else(|| ask(&goal.target)),
    };
    let accounts = goal.accounts.or(said.as_ref().map(|it| it.accounts));
    if accounts == Some(Accounts::Off) {
        return Ok(None);
    }
    let is_needed = accounts == Some(Accounts::Required);
    let key = goal.key.or_else(|| said?.key());
    match (key, session) {
        (_, None) if is_needed => Err(Stop::NoAccount),
        (Some(key), Some(session)) => match ticket(Some(session), &key) {
            Ok(ticket) => Ok(Some((key, ticket))),
            Err(Stop::NoTicket(_)) if goal.warned.contains(&Problem::OnlyAsGuest) => Ok(None),
            Err(Stop::NoTicket(error)) if !is_needed => Err(Stop::OnlyAsGuest(error)),
            Err(stop) => Err(stop),
        },
        _ => Ok(None),
    }
}

/// Asks the services for a ticket to the server with `key`.
fn ticket(
    session: Option<Arc<Mutex<Session>>>,
    key: &[u8; PUBLIC_KEY_LEN],
) -> Result<Ticket, Stop> {
    // Signed out in the meantime.
    let session = session.ok_or(Stop::NoAccount)?;
    let mut session = session.lock().unwrap_or_else(PoisonError::into_inner);
    let ticket = session.join_ticket(key).map_err(Stop::NoTicket)?;
    Ok(Ticket(ticket))
}

/// Writes the key of `target` into the file with the known servers (security.md §7.3).
fn pin(file: &Path, target: &ConnectTarget, key: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut store: PinStore = match fs::read_to_string(file) {
        Ok(text) => text.parse()?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => PinStore::default(),
        Err(error) => return Err(error.into()),
    };
    let server = ServerAddress::new(&target.host(), target.port()).ok_or("not a server")?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    store.pin(server, key.parse()?, i64::try_from(now)?)?;
    // As a whole or not at all: the client reads it meanwhile, and a lost line is a lost pin.
    let new = file.with_extension("txt.new");
    fs::write(&new, store.to_string())?;
    fs::rename(&new, file)?;
    Ok(())
}

impl Journey {
    #[cfg(all(test, unix))]
    pub(super) fn pid(&self) -> u32 {
        self.child.id()
    }

    #[cfg(all(test, unix))]
    pub(super) fn last(&self) -> Option<&Status> {
        self.last.as_ref()
    }

    fn outcome(&self, is_running: bool) -> Outcome {
        let reported = || {
            self.last
                .as_ref()
                .and_then(|it| it.dll_version.parse().ok())
        };
        // A copy that does not say its version is not another version.
        let version = self.dll_version.clone().or_else(reported);
        let launch = Launch {
            dll_path: &self.dll_path,
            dll_version: &version.unwrap_or(semver::Version::new(0, 0, 0)),
            pid: self.child.id(),
            nonce: self.request.nonce,
            is_running,
        };
        outcome::outcome(&launch, self.last.as_ref())
    }

    /// Writes down once how long it took from the button to the first connection: a ticket has to
    /// live at least that long (security.md, open questions 3 and 4).
    fn measure(&mut self) {
        let status = self.last.as_ref();
        if !self.is_measured && status.is_some_and(|it| it.server_state != ServerState::None) {
            self.is_measured = true;
            let elapsed_ms = self.goal.pressed.elapsed().as_millis() as u64;
            tracing::info!(elapsed_ms, "from Connect to the first connection");
        }
    }
}

/// The layers are console programs, and an empty black window next to the game helps nobody. What
/// they say goes into a file ([`layer_log`]).
#[cfg(windows)]
pub(super) fn hide_console(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub(super) fn hide_console(_: &mut Command) {}
