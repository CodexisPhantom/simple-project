//! The servers that the services list. Reading them needs no account.

use std::rc::Rc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sixm_layers::ConnectOrigin;
use slint::Model;

use super::{Shell, list};
use crate::config::Settings;
use crate::screens::{browser, connect};
use crate::ui::{App, ServerList};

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
        app.on_join(move |row| {
            let key = URL_SAFE_NO_PAD.decode(&*row.key).ok();
            let key = key.and_then(|it| it.try_into().ok());
            if let (Some(key), Ok(target)) = (key, row.place.address.parse()) {
                shell.change(|it| it.learn(&target, &key));
            }
            shell.connect(&row.place.address, ConnectOrigin::Browser);
        });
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
