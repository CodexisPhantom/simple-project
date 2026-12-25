//! `sixm://` links. A page on the web wrote one, so nothing starts before the user agrees (launcher.md
//! §9.3).

use std::rc::Rc;
use std::time::Duration;

use sixm_layers::links;
use slint::{ComponentHandle, TimerMode};

use super::{Shell, error_text};
use crate::args;
use crate::ui::{Ask, Problem, Question};

/// How soon after a click on a page the window asks. One look is one try to open a file.
const LOOK: Duration = Duration::from_millis(500);

impl Shell {
    /// From now on links open this launcher, also those of the next one that starts.
    pub(super) fn listen_to_links(self: &Rc<Self>) {
        let program = self.places.program.clone();
        self.work(
            move || program.map_or(Ok(()), |program| links::register(&program)),
            |_, done| {
                if let Err(error) = done {
                    tracing::info!(%error, "links do not open the launcher");
                }
            },
        );
        // One that nobody took is from another day.
        let _ = links::receive(&self.places.data);
        let shell = Rc::downgrade(self);
        self.inbox.start(TimerMode::Repeated, LOOK, move || {
            if let Some(shell) = shell.upgrade() {
                shell.look_for_link();
            }
        });
    }

    /// Takes a link that another launcher has handed over. Not while there is a question: a page that
    /// waits for the right moment would put its own under the pointer of the user.
    pub(super) fn look_for_link(&self) {
        let app = self.app();
        if app.get_ask().question != Question::None || app.get_trouble().problem != Problem::None {
            return;
        }
        let Some(link) = links::receive(&self.places.data) else {
            return;
        };
        app.window().set_minimized(false);
        if !link.is_empty() {
            self.follow(&link);
        }
    }

    /// Asks whether to go where a link leads.
    pub(super) fn follow(&self, link: &str) {
        match args::target(link) {
            Ok(target) => self.app().set_ask(Ask {
                question: Question::Link,
                subject: target.to_string().into(),
            }),
            Err(error) => self.trouble(Problem::BadAddress, "", error_text(error)),
        }
    }

    /// Links lead nowhere once SixM is gone.
    pub(super) fn forget_links(self: &Rc<Self>) {
        let program = self.places.program.clone();
        self.work(
            move || program.map_or(Ok(()), |program| links::unregister(&program)),
            |_, done| {
                if let Err(error) = done {
                    tracing::warn!(%error, "links still open the launcher");
                }
            },
        );
    }
}
