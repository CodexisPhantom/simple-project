//! The servers that the services list, and what a server says of itself. Neither needs an account.

use std::rc::Rc;
use std::sync::PoisonError;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sixm_layers::{ConnectOrigin, ConnectTarget};
use sixm_security::ServerAddress;
use sixm_security::key::PUBLIC_KEY_LEN;
use sixm_security::services::{MAX_REPORT_TEXT_BYTES, ServerInfo, info};
use slint::{ComponentHandle, Model};

use super::{Shell, list};
use crate::config::Settings;
use crate::screens::{browser, connect};
use crate::ui::{App, Greeting, ReportAnswer, Said, ServerList, ServerRow, Utf8};

/// How long a server may take to say what it is. Nobody can see that one keeps it to itself.
const PATIENCE: Duration = Duration::from_secs(2);

/// The public key of a server of the list.
fn key_of(row: &ServerRow) -> Option<[u8; PUBLIC_KEY_LEN]> {
    let key = URL_SAFE_NO_PAD.decode(&*row.key).ok();
    key.and_then(|it| it.try_into().ok())
}

/// Asks the server at `target` what it is, if it says so.
pub(super) fn ask(target: &ConnectTarget) -> Option<ServerInfo> {
    let address = ServerAddress::new(&target.host(), target.port())?;
    let answer = info::ask(&address, PATIENCE);
    answer
        .inspect_err(|error| tracing::info!(%error, %target, "the server says nothing"))
        .ok()
}

impl Shell {
    pub(super) fn listen_to_servers(self: &Rc<Self>, app: &App) {
        app.set_can_browse(self.services.is_some());
        let shell = Rc::clone(self);
        app.on_list_servers(move || shell.list_servers());
        let shell = Rc::clone(self);
        app.on_more_servers(move || {
            let next = shell.state().servers.next;
            shell.fetch_servers(next);
        });
        let shell = Rc::clone(self);
        app.on_ask_server(move |address| shell.ask_server(&address));
        let shell = Rc::clone(self);
        app.on_join(move |row| {
            if let (Some(key), Ok(target)) = (key_of(&row), row.place.address.parse()) {
                shell.change(|it| it.learn(&target, &key));
            }
            shell.connect(&row.place.address, ConnectOrigin::Browser);
        });
        app.global::<Utf8>().on_left(|text| {
            let used = i32::try_from(text.len()).unwrap_or(i32::MAX);
            MAX_REPORT_TEXT_BYTES as i32 - used
        });
        let shell = Rc::clone(self);
        app.on_send_server_report(move || shell.send_server_report());
    }

    /// Sends the report that is in the window, if the player is signed in.
    fn send_server_report(self: &Rc<Self>) {
        let app = self.app();
        let session = self.state().session.clone();
        let report = (
            session,
            key_of(&app.get_server_report()),
            browser::category(app.get_server_report_reason()),
            browser::report_text(&app.get_server_report_text()),
        );
        let (Some(session), Some(key), Some(category), Some(text)) = report else {
            return;
        };
        if app.get_waits().reporting_server {
            return;
        }
        self.wait(|it| it.reporting_server = true);
        app.set_server_report_answer(ReportAnswer::None);
        let job = move || {
            let mut session = session.lock().unwrap_or_else(PoisonError::into_inner);
            session.report_server(&key, category, &text)
        };
        self.work(job, |shell, sent| {
            shell.wait(|it| it.reporting_server = false);
            let answer = match sent {
                Ok(()) => ReportAnswer::Sent,
                Err(error) => {
                    tracing::warn!(%error, "the server is not reported");
                    if error.is_session_over() {
                        shell.session_is_over();
                    }
                    browser::report_answer(&error)
                }
            };
            shell.app().set_server_report_answer(answer);
        });
    }

    /// Shows what the server at `address` says of itself, unless the user goes on typing.
    fn ask_server(self: &Rc<Self>, address: &str) {
        let said = |said| Greeting {
            said,
            ..Greeting::default()
        };
        self.state().asked = address.to_owned();
        let Ok(target) = address.trim().parse::<ConnectTarget>() else {
            return self.app().set_greeting(said(Said::Nothing));
        };
        self.app().set_greeting(said(Said::Asking));
        let (ask, address) = (self.places.ask, address.to_owned());
        self.work(
            move || ask(&target),
            move |shell, info| {
                if shell.state().asked == address {
                    let greeting = browser::greeting(info.as_ref());
                    shell.app().set_greeting(greeting);
                }
            },
        );
    }

    /// Asks for the first page with the filter of the window. The old list stays until the answer.
    pub(super) fn list_servers(self: &Rc<Self>) {
        self.fetch_servers(0);
    }

    fn fetch_servers(self: &Rc<Self>, page: u16) {
        let Some(services) = self.services.clone() else {
            return;
        };
        let query = browser::query(&self.app().get_filter(), page);
        let step = {
            let servers = &mut self.state().servers;
            servers.step += 1;
            servers.step
        };
        self.wait(|it| it.servers = true);
        self.work(
            move || services?.client.browse(&query),
            move |shell, answer| {
                if shell.state().servers.step != step {
                    return;
                }
                shell.wait(|it| it.servers = false);
                let app = shell.app();
                match answer {
                    Ok(answer) => {
                        let state = &mut *shell.state();
                        state.servers.add(page, answer);
                        app.set_servers(ServerList {
                            servers: list(state.servers.rows(&state.settings)),
                            has_more: state.servers.has_more,
                            ..ServerList::default()
                        });
                    }
                    Err(error) => {
                        tracing::warn!(%error, page, "no list of servers");
                        // Rows of another filter would be wrong; the pages before this one are not.
                        let mut servers = match page {
                            0 => ServerList::default(),
                            _ => app.get_servers(),
                        };
                        servers.trouble = browser::trouble(&error);
                        servers.details = error.to_string().into();
                        app.set_servers(servers);
                    }
                }
            },
        );
    }

    /// The stars of the list, after one of them changed.
    pub(super) fn show_favorites(&self, settings: &Settings) {
        let servers = self.app().get_servers().servers;
        for (at, mut row) in servers.iter().enumerate() {
            let Ok(target) = row.place.address.parse() else {
                continue;
            };
            row.place = connect::place(&target, settings);
            servers.set_row_data(at, row);
        }
    }
}
