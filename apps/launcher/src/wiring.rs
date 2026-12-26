//! Between the window and the rest: every callback of `ui/app.slint` ends here.

mod account;
mod browse;
mod diagnostics;
mod jobs;
mod layer;
mod layer_log;
mod links;
mod saves;
mod servers;
#[cfg(test)]
mod tests;
mod trip;
mod update;

use std::cell::{RefCell, RefMut};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use sixm_common::Role;
use sixm_layers::credentials::SystemStore;
use sixm_layers::process::{ProcessProbe, SystemProbe};
use sixm_layers::report::Report;
use sixm_layers::{AddressError, Channel, ConnectOrigin, ConnectTarget, Detection, Environment};
use sixm_proto::MAX_NAME_BYTES;
use sixm_security::services::{ServerInfo, ServicesError, Session, Surroundings, TokenStore};
use sixm_telemetry::SystemClock;
use slint::{ComponentHandle, ModelRc, Timer, VecModel};

use crate::config::{Settings, SettingsFile, Unread};
use crate::error::Error;
use crate::scenery;
use crate::screens::browser::Catalog;
use crate::screens::connect;
use crate::screens::home::{self, Known};
use crate::ui::{App, Ask, Place, Problem, Question, Screen, Texts, Trouble, Waits};
use crate::wiring::trip::{Goal, Journey};
use crate::wiring::update::Updates;

/// The licenses of what else is in this program, made by `cargo xtask licenses`.
const LICENSES: &str = include_str!("../../../THIRD_PARTY_LICENSES.txt");

/// Opens the window and stays until it is closed.
pub fn run(link: Option<&str>, program: Option<PathBuf>) -> Result<(), Error> {
    let app = App::new()?;
    let shell = Shell::new(&app, Places::of_this_user(program));
    scenery::follow(&app);
    shell.find_layer();
    shell.look_at_status();
    shell.start_updates();
    shell.resume_account();
    shell.listen_to_links();
    if let Some(link) = link {
        shell.follow(link);
    }
    let ran = app.run();
    // What Cancel has begun to end is not to go on without the launcher.
    trip::wait_for_end(&shell.ending);
    ran?;
    Ok(())
}

/// Where everything is.
struct Places {
    /// This program, where it was when it started.
    program: Option<PathBuf>,
    /// `%LOCALAPPDATA%\SixM`: the settings, and what the client writes.
    data: PathBuf,
    /// Folders for a report, the best one first (launcher.md §10).
    exports: Vec<PathBuf>,
    /// Where layers are.
    environment: Environment,
    /// Says which programs run.
    probe: Arc<dyn ProcessProbe + Send + Sync>,
    /// Where the session of the player is, unless it is where the system keeps secrets.
    store: Option<Arc<dyn TokenStore>>,
    /// Where updates come from, if this launcher knows a server.
    updates: Option<Arc<Updates>>,
    /// Asks a server what it is.
    ask: fn(&ConnectTarget) -> Option<ServerInfo>,
    /// Opens a text file in the program that the player reads such files with.
    open: fn(&Path),
}

impl Places {
    fn of_this_user(program: Option<PathBuf>) -> Self {
        let data = sixm_telemetry::paths::data_dir(Role::Launcher);
        let beside = program.as_deref().and_then(Path::parent);
        let exports = beside.into_iter().chain([&*data]);
        Self {
            exports: exports.map(|it| it.join("exports")).collect(),
            environment: layer::environment(),
            probe: Arc::new(SystemProbe),
            store: None,
            updates: Updates::of_this_build(),
            ask: servers::ask,
            open: open_file,
            data,
            program,
        }
    }
}

/// The window with what is behind it.
struct Shell {
    app: slint::Weak<App>,
    places: Places,
    /// The services, if this launcher knows any.
    services: Option<Result<Surroundings, ServicesError>>,
    jobs: jobs::Jobs,
    /// The start that is being ended.
    ending: trip::Ending,
    /// Runs while a game that this launcher started does.
    look: Timer,
    /// Looks for a link that another launcher hands over.
    inbox: Timer,
    state: RefCell<State>,
}

struct State {
    file: SettingsFile,
    settings: Settings,
    /// What the last search found.
    found: Vec<Detection>,
    has_searched: bool,
    /// Shown to the user, and not written yet.
    report: Option<Report>,
    known: Known,
    servers: Catalog,
    /// The address that a server was asked at last.
    asked: String,
    /// Only another thread waits for it: it may talk to the services.
    session: Option<Arc<Mutex<Session>>>,
    way: browse::Way,
    goal: Option<Goal>,
    journey: Option<Journey>,
    /// The copy of the saves that the open question is about.
    asked_copy: Option<sixm_layers::saves::Copied>,
}

impl Shell {
    /// Reads the settings, fills the window, and answers its callbacks from now on.
    fn new(app: &App, places: Places) -> Rc<Self> {
        let config = places.data.join("config.toml");
        let (file, settings, unread) = SettingsFile::load(config);
        let store = places.store.clone();
        let services = settings.services.client().map(|client| {
            let client = client?;
            Ok(Surroundings {
                store: store.unwrap_or_else(|| Arc::new(SystemStore::new(client.base_url()))),
                clock: Arc::new(SystemClock),
                client,
            })
        });
        let shell = Rc::new(Self {
            app: app.as_weak(),
            places,
            services,
            jobs: jobs::Jobs::default(),
            ending: trip::Ending::default(),
            look: Timer::default(),
            inbox: Timer::default(),
            state: RefCell::new(State {
                file,
                settings,
                found: Vec::new(),
                has_searched: false,
                report: None,
                known: Known::default(),
                servers: Catalog::default(),
                asked: String::new(),
                session: None,
                way: browse::Way::default(),
                goal: None,
                journey: None,
                asked_copy: None,
            }),
        });
        app.set_usual_port(sixm_proto::DEFAULT_PORT.to_string().into());
        shell.show_versions(|_| {});
        shell.show_settings();
        if let Some(why) = unread {
            let why = match why {
                Unread::Refused(why) => why,
                Unread::Failed(error) => error.to_string(),
            };
            tracing::warn!(%why, "the settings are the defaults");
            shell.settings_are_lost(why);
        }
        shell.listen(app);
        shell.listen_to_setup(app);
        shell.listen_to_browser(app);
        shell.listen_to_servers(app);
        shell.listen_to_account(app);
        shell.listen_to_diagnostics(app);
        shell.listen_to_updates(app);
        shell.listen_to_saves(app);
        shell
    }

    fn app(&self) -> App {
        // Every call comes from the window or from its event loop.
        self.app.upgrade().expect("the window is there")
    }

    fn state(&self) -> RefMut<'_, State> {
        self.state.borrow_mut()
    }

    fn listen(self: &Rc<Self>, app: &App) {
        let shell = Rc::clone(self);
        app.on_visited(move |screen| shell.visited(screen));
        let shell = Rc::clone(self);
        app.on_connect(move |address| {
            let is_last = shell.app().get_last().address == address;
            let origin = if is_last {
                ConnectOrigin::Last
            } else {
                ConnectOrigin::Field
            };
            shell.connect(&address, origin);
        });
        let shell = Rc::clone(self);
        app.on_cancel_trip(move || shell.turn_back());
        let shell = Rc::clone(self);
        app.on_retry(move || shell.retry());
        let shell = Rc::clone(self);
        app.on_star(move |address| {
            if let Ok(target) = address.parse() {
                let key = shell.state().servers.key_of(&target);
                shell.change(|it| {
                    it.star(&target);
                    if let Some(key) = key.filter(|_| it.is_favorite(&target)) {
                        it.learn(&target, &key);
                    }
                });
            }
        });
        let shell = Rc::clone(self);
        app.on_clear_recent(move || {
            shell.change(|it| {
                it.connect.recent.clear();
                it.connect.last.clear();
            });
        });
        let shell = Rc::clone(self);
        app.on_set_check_on_start(move |on| shell.change(|it| it.updates.auto_check_on_start = on));
        let shell = Rc::clone(self);
        app.on_set_include_dumps(move |on| shell.change(|it| it.report.include_dumps = on));
        let shell = Rc::clone(self);
        app.on_set_include_layer_log(move |on| shell.change(|it| it.report.include_layer_log = on));
        let shell = Rc::clone(self);
        app.on_set_guest_name(move |name| shell.set_guest_name(&name));
        let shell = Rc::clone(self);
        app.on_set_channel(move |index| shell.ask_for_channel(channel_at(index)));
        let shell = Rc::clone(self);
        app.on_agreed(move |ask| shell.agreed(&ask));
        let shell = Rc::clone(self);
        app.on_declined(move |ask| {
            // The game waits for the answer, and has no other server to go to.
            if ask.question == Question::Trust {
                shell.turn_back();
            }
        });
        let shell = Rc::clone(self);
        app.on_copy_trouble(move || shell.copy_trouble());
        let shell = Rc::clone(self);
        app.on_show_licenses(move || shell.show_licenses());
    }

    /// Writes the licenses where the player can read them, opens the file, and says where it is.
    fn show_licenses(&self) {
        let file = self.places.data.join("licenses.txt");
        let written = std::fs::create_dir_all(&self.places.data)
            .and_then(|()| std::fs::write(&file, LICENSES));
        if let Err(error) = &written {
            tracing::warn!(%error, "the licenses cannot be written");
        } else {
            (self.places.open)(&file);
        }
        let app = self.app();
        app.set_licenses_failed(written.is_err());
        app.set_licenses_file(file.display().to_string().into());
    }

    fn visited(self: &Rc<Self>, screen: Screen) {
        match screen {
            Screen::Browser => self.list_servers(),
            Screen::Setup if !self.state().has_searched => self.search(),
            Screen::Settings => self.show_saves(),
            Screen::Diagnostics => {
                self.look_at_copies();
                self.look_at_status();
            }
            _ => {}
        }
    }

    /// Says what goes on, or that it is over.
    fn wait(&self, change: impl FnOnce(&mut Waits)) {
        let app = self.app();
        let mut waits = app.get_waits();
        change(&mut waits);
        app.set_waits(waits);
    }

    /// Learns something about the versions, and shows them.
    fn show_versions(&self, learn: impl FnOnce(&mut Known)) {
        let versions = {
            let known = &mut self.state().known;
            learn(known);
            home::versions(known)
        };
        self.app().set_versions(versions);
    }

    fn trouble(&self, problem: Problem, subject: &str, details: String) {
        let app = self.app();
        app.set_can_retry(false);
        app.set_trouble(Trouble {
            problem,
            subject: subject.into(),
            details: details.into(),
        });
    }

    /// What a user pastes into a question to somebody else.
    fn copy_trouble(&self) {
        let app = self.app();
        let texts = app.global::<Texts>();
        let trouble = app.get_trouble();
        let lines = [
            texts.invoke_problem(trouble.problem, trouble.subject.clone()),
            texts.invoke_cause(trouble.problem, trouble.subject),
            trouble.details,
        ];
        let lines = lines
            .iter()
            .map(|it| it.as_str())
            .filter(|it| !it.is_empty());
        app.invoke_copy(lines.collect::<Vec<_>>().join("\n").into());
    }

    /// Changes the settings, and shows and saves them.
    fn change(&self, change: impl FnOnce(&mut Settings)) {
        let saved = {
            let state = &mut *self.state();
            change(&mut state.settings);
            state.file.save(&state.settings)
        };
        self.show_settings();
        if let Err(error) = saved {
            tracing::warn!(%error, "the settings are not saved");
            // Once is enough: Settings keeps saying it.
            if !self.app().get_is_read_only() {
                self.settings_are_lost(error.to_string());
            }
        } else {
            self.app().set_is_read_only(false);
        }
    }

    /// One that a server would refuse is not kept.
    fn set_guest_name(&self, name: &str) {
        let is_wrong = is_too_long(name);
        self.app().set_is_name_wrong(is_wrong);
        if !is_wrong {
            self.change(|it| it.client.name = name.to_owned());
        }
    }

    fn settings_are_lost(&self, details: String) {
        self.app().set_is_read_only(true);
        self.trouble(Problem::SettingsRefused, "", details);
    }

    fn show_settings(&self) {
        let app = self.app();
        let settings = &self.state().settings;
        let last = settings.connect.last.parse().ok();
        app.set_last(last.map_or_else(Place::default, |it| connect::place(&it, settings)));
        app.set_favorites(list(connect::places(&settings.favorites.servers, settings)));
        app.set_recent(list(connect::known(settings)));
        self.show_favorites(settings);
        app.set_channel(match settings.channel {
            Channel::Stable => 0,
            Channel::Beta => 1,
        });
        app.set_check_on_start(settings.updates.auto_check_on_start);
        app.set_include_dumps(settings.report.include_dumps);
        app.set_include_layer_log(settings.report.include_layer_log);
        app.set_guest_name(settings.client.name.as_str().into());
        app.set_is_name_wrong(is_too_long(&settings.client.name));
        app.set_cef_version(settings.cef.version.as_str().into());
        app.set_has_game(!settings.game.exe.as_os_str().is_empty());
        app.set_game(settings.game.exe.to_string_lossy().as_ref().into());
    }

    /// A channel brings other versions to the user, so one click is not enough.
    fn ask_for_channel(&self, channel: Channel) {
        self.app().set_ask(Ask {
            question: Question::Channel,
            subject: match channel {
                Channel::Stable => "Stable",
                Channel::Beta => "Beta",
            }
            .into(),
        });
    }

    fn agreed(self: &Rc<Self>, ask: &Ask) {
        match ask.question {
            Question::None => {}
            Question::Channel => {
                let channel = channel_at(i32::from(ask.subject == "Beta"));
                tracing::info!(?channel, "the user switches");
                self.change(|it| it.channel = channel);
                self.show_versions(|it| (it.offered, it.needed_launcher) = (None, None));
                self.look_for_updates(false);
            }
            Question::RemoveCopy => self.remove_copy(PathBuf::from(ask.subject.as_str())),
            Question::TakeAway => self.take_away(),
            Question::Link => self.connect(&ask.subject, ConnectOrigin::Uri),
            Question::Restart => self.restart(&ask.subject),
            Question::Trust => self.trust(),
            Question::SendReport | Question::SendDump => self.send_report(),
            Question::Launcher => self.renew_launcher(&ask.subject),
            Question::PutBack | Question::PutBackElsewhere => self.put_back(),
        }
    }
}

/// Whether a server refuses the name as a guest. The client sends it trimmed.
fn is_too_long(name: &str) -> bool {
    name.trim().len() > MAX_NAME_BYTES
}

/// The channels in the order of their buttons.
fn channel_at(index: i32) -> Channel {
    if index == 1 {
        Channel::Beta
    } else {
        Channel::Stable
    }
}

fn list<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

fn error_text(error: AddressError) -> String {
    let text = error.to_string();
    let mut letters = text.chars();
    // A sentence of its own in the window.
    letters
        .next()
        .map_or_else(String::new, |it| it.to_uppercase().chain(letters).collect())
}

fn open_file(file: &Path) {
    let program = if cfg!(windows) {
        "explorer.exe"
    } else {
        "xdg-open"
    };
    if let Err(error) = std::process::Command::new(program).arg(file).spawn() {
        tracing::warn!(%error, "the file does not open");
    }
}
