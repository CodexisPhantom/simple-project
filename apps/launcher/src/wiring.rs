//! Between the window and the rest: every callback of `ui/app.slint` ends here.

use std::cell::{RefCell, RefMut};
use std::path::PathBuf;
use std::rc::Rc;

use sixm_common::Role;
use sixm_layers::{AddressError, Channel, ConnectTarget};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::config::{Settings, SettingsFile, Unread};
use crate::error::Error;
use crate::screens::{connect, home};
use crate::ui::{App, Ask, Place, Problem, Question, Trouble};

#[cfg(test)]
mod tests;

/// Opens the window and stays until it is closed.
pub fn run(link: Option<Result<ConnectTarget, AddressError>>) -> Result<(), Error> {
    let app = App::new()?;
    let folder = sixm_telemetry::paths::data_dir(Role::Launcher);
    let shell = Shell::new(&app, folder);
    match link {
        Some(Ok(target)) => shell.ask_about(&target),
        Some(Err(error)) => app.set_trouble(bad_address(error)),
        None => {}
    }
    app.run()?;
    Ok(())
}

/// The window with what is behind it.
struct Shell {
    app: slint::Weak<App>,
    state: RefCell<State>,
}

struct State {
    file: SettingsFile,
    settings: Settings,
}

impl Shell {
    /// Reads the settings in `folder`, fills the window, and answers its callbacks from now on.
    fn new(app: &App, folder: PathBuf) -> Rc<Self> {
        let (file, settings, unread) = SettingsFile::load(folder.join("config.toml"));
        let shell = Rc::new(Self {
            app: app.as_weak(),
            state: RefCell::new(State { file, settings }),
        });
        app.set_usual_port(sixm_proto::DEFAULT_PORT.to_string().into());
        app.set_versions(home::versions());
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
        app.on_star(move |address| {
            if let Ok(target) = address.parse() {
                shell.change(|it| it.star(&target));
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
        app.on_set_game(move |path| shell.set_game(path.trim().trim_matches('"')));
        let shell = Rc::clone(self);
        app.on_set_channel(move |index| shell.ask_for_channel(channel_at(index)));
        let shell = Rc::clone(self);
        app.on_agreed(move |ask| shell.agreed(&ask));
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

    fn settings_are_lost(&self, details: String) {
        let app = self.app();
        app.set_is_read_only(true);
        app.set_trouble(Trouble {
            problem: Problem::SettingsRefused,
            subject: "".into(),
            details: details.into(),
        });
    }

    fn show_settings(&self) {
        let app = self.app();
        let settings = &self.state().settings;
        let last = settings.connect.last.parse().ok();
        app.set_last(last.map_or_else(Place::default, |it| connect::place(&it, settings)));
        app.set_favorites(list(connect::places(&settings.favorites.servers, settings)));
        app.set_recent(list(connect::known(settings)));
        app.set_channel(match settings.channel {
            Channel::Stable => 0,
            Channel::Beta => 1,
        });
        app.set_check_on_start(settings.updates.auto_check_on_start);
        app.set_include_dumps(settings.report.include_dumps);
        app.set_include_layer_log(settings.report.include_layer_log);
        app.set_cef_version(settings.cef.version.as_str().into());
        app.set_game(settings.game.exe.to_string_lossy().as_ref().into());
    }

    fn set_game(&self, path: &str) {
        let path = PathBuf::from(path);
        let is_file = path.is_file();
        self.app().set_is_game_wrong(!is_file);
        if is_file {
            self.change(|it| it.game.exe = path);
        }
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

    fn agreed(&self, ask: &Ask) {
        if ask.question == Question::Channel {
            let channel = channel_at(i32::from(ask.subject == "Beta"));
            tracing::info!(?channel, "the user switches");
            self.change(|it| it.channel = channel);
        }
    }

    /// A page on the web wrote the link, so nothing starts before the user agrees (launcher.md §9.3).
    fn ask_about(&self, target: &ConnectTarget) {
        self.app().set_ask(Ask {
            question: Question::Link,
            subject: target.to_string().into(),
        });
    }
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

fn bad_address(error: AddressError) -> Trouble {
    Trouble {
        problem: Problem::BadAddress,
        subject: slint::SharedString::new(),
        details: error.to_string().into(),
    }
}
