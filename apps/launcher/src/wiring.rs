//! Between the window and the rest: every callback of `ui/app.slint` ends here.

use sixm_layers::{AddressError, ConnectTarget};
use slint::ComponentHandle;

use crate::error::Error;
use crate::screens::home;
use crate::ui::{App, Ask, Problem, Question, Trouble};

/// Opens the window and stays until it is closed.
pub fn run(link: Option<Result<ConnectTarget, AddressError>>) -> Result<(), Error> {
    let app = App::new()?;
    connect(&app);
    match link {
        Some(Ok(target)) => ask_about(&app, &target),
        Some(Err(error)) => app.set_trouble(bad_address(error)),
        None => {}
    }
    app.run()?;
    Ok(())
}

fn connect(app: &App) {
    app.set_usual_port(sixm_proto::DEFAULT_PORT.to_string().into());
    app.set_versions(home::versions());
}

/// A page on the web wrote the link, so nothing starts before the user agrees (launcher.md §9.3).
fn ask_about(app: &App, target: &ConnectTarget) {
    app.set_ask(Ask {
        question: Question::Link,
        subject: target.to_string().into(),
    });
}

fn bad_address(error: AddressError) -> Trouble {
    Trouble {
        problem: Problem::BadAddress,
        subject: slint::SharedString::new(),
        details: error.to_string().into(),
    }
}
