//! The list of the services, as the window shows it.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sixm_layers::ConnectTarget;
use sixm_proto::{PROTOCOL, decode_version, encode_version};
use sixm_security::Accounts;
use sixm_security::key::PUBLIC_KEY_LEN;
use sixm_security::listing::{Listing, ListingPage};
use sixm_security::services::{
    BrowseQuery, MAX_REPORT_TEXT_BYTES, ReportCategory, ServerInfo, ServicesError, Sort,
};

use super::connect;
use crate::config::Settings;
use crate::ui::{
    Filter, Greeting, ListTrouble, Needs, ReportAnswer, ReportReason, Said, ServerRow,
};

/// The pages that are there.
#[derive(Default)]
pub struct Catalog {
    servers: Vec<Listing>,
    /// The page that comes next.
    pub next: u16,
    pub has_more: bool,
    /// Goes up with every request, so that a slow answer does not come after the one of a newer
    /// question.
    pub step: u32,
}

impl Catalog {
    /// Takes in page `number`. The first one begins a new list.
    pub fn add(&mut self, number: u16, page: ListingPage) {
        if number == 0 {
            self.servers.clear();
        }
        // A server that lost players since the last page is on this one again.
        for server in page.servers {
            let key = server.server_key;
            if self.servers.iter().all(|it| it.server_key != key) {
                self.servers.push(server);
            }
        }
        self.next = number.saturating_add(1);
        self.has_more = page.has_more && self.next > number;
    }

    /// The key of the server at `target`, if the list has one there.
    pub fn key_of(&self, target: &ConnectTarget) -> Option<[u8; PUBLIC_KEY_LEN]> {
        let mut servers = self.servers.iter();
        let server = servers.find(|it| it.address.parse().as_ref() == Ok(target));
        server.map(|it| it.server_key)
    }

    /// Whether the server with `key` wants accounts, if it is on the list.
    pub fn accounts_of(&self, key: &[u8; PUBLIC_KEY_LEN]) -> Option<Accounts> {
        let server = self.servers.iter().find(|it| it.server_key == *key);
        server.map(|it| it.accounts)
    }

    /// A row for every server that a player can go to.
    pub fn rows(&self, settings: &Settings) -> Vec<ServerRow> {
        let rows = self.servers.iter().filter_map(|it| row(it, settings));
        rows.collect()
    }
}

fn row(server: &Listing, settings: &Settings) -> Option<ServerRow> {
    let target: ConnectTarget = server.address.parse().ok()?;
    Some(ServerRow {
        place: connect::place(&target, settings),
        key: URL_SAFE_NO_PAD.encode(server.server_key).into(),
        name: (&server.name).into(),
        about: about(&server.region, &server.tags).into(),
        players: server.players_online.into(),
        places: server.max_players.into(),
        version: other_version(server.protocol_version).into(),
        needs_account: server.accounts == Accounts::Required,
    })
}

fn about(region: &str, tags: &[String]) -> String {
    let mut about = vec![region];
    about.extend(tags.iter().map(String::as_str));
    about.retain(|it| !it.is_empty());
    about.join(", ")
}

/// Empty for the protocol of this launcher.
fn other_version(protocol: u16) -> String {
    if protocol == encode_version(PROTOCOL) {
        return String::new();
    }
    decode_version(protocol).to_string()
}

/// What a server answered, or that it did not.
pub fn greeting(info: Option<&ServerInfo>) -> Greeting {
    let Some(info) = info else {
        return Greeting {
            said: Said::Silent,
            ..Greeting::default()
        };
    };
    Greeting {
        said: Said::Something,
        name: (&info.name).into(),
        description: (&info.description).into(),
        about: about(&info.region, &info.tags).into(),
        players: info.players_online.into(),
        places: info.max_players.into(),
        needs: match info.accounts {
            Accounts::Required => Needs::Account,
            Accounts::Optional => Needs::Any,
            Accounts::Off => Needs::NoAccount,
        },
        version: other_version(info.protocol).into(),
    }
}

/// What the services are asked for one page.
pub fn query(filter: &Filter, page: u16) -> BrowseQuery {
    let text = |it: &str| Some(it.trim().to_owned()).filter(|it| !it.is_empty());
    BrowseQuery {
        page,
        region: text(&filter.region),
        tag: text(&filter.tag),
        protocol: (!filter.every_version).then(|| encode_version(PROTOCOL)),
        name: text(&filter.name),
        sort: if filter.by_name {
            Sort::Name
        } else {
            Sort::Players
        },
    }
}

pub fn trouble(error: &ServicesError) -> ListTrouble {
    match error {
        ServicesError::Unreachable(_) => ListTrouble::Offline,
        ServicesError::Refused { status: 429, .. } => ListTrouble::Busy,
        ServicesError::Refused { status: 500.., .. } => ListTrouble::Offline,
        _ => ListTrouble::Refused,
    }
}

/// The category of a reason, if one is chosen.
pub fn category(reason: ReportReason) -> Option<ReportCategory> {
    match reason {
        ReportReason::None => None,
        ReportReason::Impersonation => Some(ReportCategory::Impersonation),
        ReportReason::Abusive => Some(ReportCategory::AbusiveNameOrTags),
        ReportReason::FakeCounts => Some(ReportCategory::FakeCounts),
        ReportReason::Other => Some(ReportCategory::Other),
    }
}

/// The text of a report as the services take it, or `None` if it is too long for them.
pub fn report_text(typed: &str) -> Option<String> {
    // A pasted tab is a control character to them, and they would refuse the whole report for it.
    let text = typed
        .trim()
        .replace(|it: char| it != '\n' && it.is_control(), " ");
    (text.len() <= MAX_REPORT_TEXT_BYTES).then_some(text)
}

/// The one thing to say when a report did not go.
pub fn report_answer(error: &ServicesError) -> ReportAnswer {
    let ServicesError::Refused { status, code, .. } = error else {
        return ReportAnswer::Offline;
    };
    match (status, &**code) {
        (401, _) => ReportAnswer::Over,
        (403, "email_not_verified") => ReportAnswer::Unconfirmed,
        (404, _) => ReportAnswer::Gone,
        (429, _) => ReportAnswer::TooMany,
        (500.., _) => ReportAnswer::Offline,
        _ => ReportAnswer::Refused,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(number: u8, address: &str) -> Listing {
        Listing {
            server_key: [number; 32],
            name: format!("Server {number}"),
            address: address.to_owned(),
            region: "eu".to_owned(),
            tags: vec!["rp".to_owned(), "drift".to_owned()],
            players_online: 31,
            max_players: 64,
            protocol_version: encode_version(PROTOCOL),
            accounts: Accounts::Required,
            last_seen: 0,
        }
    }

    #[test]
    fn a_server_on_two_pages_is_one_row() {
        let mut catalog = Catalog::default();
        let page = |servers, has_more| ListingPage { servers, has_more };
        let (one, two) = (server(1, "192.0.2.1:30210"), server(2, "192.0.2.2:7"));
        catalog.add(0, page(vec![one, two.clone()], true));
        assert!(catalog.has_more);
        catalog.add(1, page(vec![two, server(3, "192.0.2.3:7")], false));
        assert_eq!((catalog.next, catalog.has_more), (2, false));
        assert_eq!(catalog.rows(&Settings::default()).len(), 3);
        catalog.add(0, page(vec![server(4, "192.0.2.4:7")], false));
        assert_eq!(catalog.rows(&Settings::default()).len(), 1);
        // There is no page after the last number.
        catalog.add(u16::MAX, page(Vec::new(), true));
        assert!(!catalog.has_more);
    }

    #[test]
    fn a_row_says_what_a_player_wants_to_know() {
        let mut settings = Settings::default();
        settings.star(&"192.0.2.1".parse().expect("an address"));
        let shown = row(&server(1, "192.0.2.1:30210"), &settings).expect("a row");
        assert_eq!(shown.place.address, "192.0.2.1");
        assert!(shown.place.favorite);
        assert_eq!(shown.about, "eu, rp, drift");
        assert_eq!((shown.players, shown.places), (31, 64));
        assert_eq!(shown.version, "");
        assert!(shown.needs_account);

        let mut other = server(2, "192.0.2.2:7");
        other.protocol_version = 0x0102;
        other.region.clear();
        other.tags.clear();
        let shown = row(&other, &settings).expect("a row");
        assert_eq!((&*shown.version, &*shown.about), ("1.2", ""));
        assert!(row(&server(3, "not an address"), &settings).is_none());
    }

    #[test]
    fn the_text_of_a_report_is_measured_in_bytes() {
        // Two bytes each.
        let text = "\u{e9}".repeat(256);
        assert_eq!(report_text(&format!(" {text}\n")), Some(text.clone()));
        assert_eq!(report_text(&format!("{text}a")), None);
        assert_eq!(report_text("a\tb\r\nc").as_deref(), Some("a b \nc"));
    }

    #[test]
    fn an_empty_field_filters_nothing() {
        let mut filter = Filter {
            name: "  ".into(),
            every_version: true,
            ..Filter::default()
        };
        assert_eq!(query(&filter, 0), BrowseQuery::default());
        filter.region = " eu ".into();
        filter.every_version = false;
        filter.by_name = true;
        let asked = query(&filter, 2);
        assert_eq!(asked.region.as_deref(), Some("eu"));
        assert_eq!(asked.protocol, Some(encode_version(PROTOCOL)));
        assert_eq!((asked.page, asked.sort), (2, Sort::Name));
    }
}
