//! The saves of the game: what Settings says of their copies, and putting one back (launcher.md
//! §9.5). The copy before a start is part of the trip.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::SystemTime;

use sixm_layers::process::require_closed;
use sixm_layers::saves::{self, Copied};

use super::{Shell, list};
use crate::ui::{App, Ask, Notice, Problem, Question, SaveCopy, SavesView};

impl Shell {
    pub(super) fn listen_to_saves(self: &Rc<Self>, app: &App) {
        let shell = Rc::clone(self);
        app.on_put_back(move |name| shell.ask_to_put_back(&name));
        let shell = Rc::clone(self);
        app.on_open_saves(move || {
            if let Some((profile, ..)) = shell.in_use() {
                (shell.places.open)(&shell.copies_folder().join(profile.id.as_str()));
            }
        });
    }

    /// Where the copies are.
    pub(super) fn copies_folder(&self) -> PathBuf {
        self.places.data.join("saves")
    }

    /// The copies of the layer in use.
    pub(super) fn show_saves(&self) {
        let view = self.in_use().map(|(profile, ..)| {
            let copies = saves::copies(&self.copies_folder(), profile.id);
            let copy = |it: Copied| SaveCopy {
                when: it.when().into(),
                name: it.name.into(),
            };
            SavesView {
                is_shown: true,
                is_known: profile.saves.is_some(),
                copies: list(copies.into_iter().map(copy).collect()),
            }
        });
        self.app().set_saves(view.unwrap_or_default());
    }

    /// Looks where the layer keeps its saves now, and asks. A copy that came from somewhere else
    /// goes back there, and the question says so.
    fn ask_to_put_back(self: &Rc<Self>, name: &str) {
        let Some((profile, root, _)) = self.in_use() else {
            return;
        };
        if self.state().journey.is_some() {
            let name = self.app().get_layer().name.to_string();
            return self.trouble(Problem::LayerRuns, &name, String::new());
        }
        let copies = saves::copies(&self.copies_folder(), profile.id);
        let Some(copy) = copies.into_iter().find(|it| it.name == name) else {
            return self.show_saves();
        };
        let game = self.state().settings.game.exe.clone();
        let environment = self.places.environment.clone();
        self.wait(|it| it.saves = true);
        self.work(
            move || saves::find(profile, &root, &game, &environment),
            move |shell, found| {
                shell.wait(|it| it.saves = false);
                let record = &copy.record;
                let is_there = found
                    .ok()
                    .flatten()
                    .is_some_and(|it| (&it.folder, it.title) == (&record.folder, record.title));
                let (question, subject) = match is_there {
                    true => (Question::PutBack, copy.when()),
                    false => {
                        let from = record.folder.display();
                        let subject = format!("{}\n{from}", copy.when());
                        (Question::PutBackElsewhere, subject)
                    }
                };
                shell.state().asked_copy = Some(copy);
                let subject = subject.into();
                shell.app().set_ask(Ask { question, subject });
            },
        );
    }

    pub(super) fn put_back(self: &Rc<Self>) {
        let Some(copy) = self.state().asked_copy.take() else {
            return;
        };
        let Some((profile, root, _)) = self.in_use() else {
            return;
        };
        let store = self.copies_folder();
        let probe = self.places.probe.clone();
        self.wait(|it| it.saves = true);
        self.work(
            move || {
                require_closed(&*probe, profile, &root)?;
                saves::put_back(&store, &copy, SystemTime::now())
            },
            |shell, done| {
                shell.wait(|it| it.saves = false);
                match done {
                    Ok(()) => shell.app().set_notice(Notice::SavesPutBack),
                    Err(error) => {
                        shell.trouble(Problem::SavesNotPutBack, "", error.to_string());
                    }
                }
                shell.show_saves();
            },
        );
    }
}
