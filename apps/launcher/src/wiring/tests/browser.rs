//! The list of servers, from services that listen on this machine.

use std::sync::mpsc::{Receiver, channel};

use sixm_proto::{PROTOCOL, encode_version};
use sixm_security::Accounts;
use sixm_security::listing::{LISTINGS_PER_PAGE, Listing, ListingPage};

use super::http::{Asked, Services};
use super::*;
use crate::ui::{Filter, ListTrouble};

const SERVERS: usize = 120;

fn server(number: usize) -> Listing {
    let mut server_key = [0; 32];
    server_key[..8].copy_from_slice(&number.to_le_bytes());
    Listing {
        server_key,
        name: format!("Server {number}"),
        address: format!("192.0.2.{number}:30210"),
        region: "eu".to_owned(),
        tags: Vec::new(),
        players_online: 200 - number as u16,
        max_players: 0,
        protocol_version: encode_version(PROTOCOL),
        accounts: Accounts::Optional,
        last_seen: 0,
    }
}

/// Lists [`SERVERS`] servers, and sends what it was asked.
fn services() -> (Services, Receiver<Asked>) {
    let (send, asked) = channel();
    let services = Services::new(move |it| {
        let page = it.path.split_once("page=").expect("a page").1;
        let page: usize = page.split('&').next().unwrap().parse().unwrap();
        let first = page * LISTINGS_PER_PAGE;
        let answer = ListingPage {
            servers: (first..SERVERS.min(first + LISTINGS_PER_PAGE))
                .map(server)
                .collect(),
            has_more: first + LISTINGS_PER_PAGE < SERVERS,
        };
        let (path, head) = (it.path.clone(), it.head.clone());
        let body = String::new();
        let is_zip = false;
        let _ = send.send(Asked {
            path,
            head,
            body,
            is_zip,
        });
        (200, answer.encode())
    });
    (services, asked)
}

pub fn with_services(app: &App, folder: &Path, address: &str) -> Rc<Shell> {
    let settings = format!("schema = 1\n\n[services]\nbase_url = \"{address}\"\n");
    fs::write(folder.join("config.toml"), settings).expect("a file");
    Shell::new(app, places(folder))
}

#[test]
fn a_launcher_without_services_has_no_list() {
    let folder = folder("no-services");
    let (app, _window) = open();
    let shell = Shell::new(&app, places(&folder));
    // A build for some services has theirs.
    assert_eq!(
        app.get_can_browse(),
        option_env!("SIXM_SERVICES_URL").is_some()
    );
    drop(shell);
}

#[test]
fn the_list_grows_page_by_page_and_needs_no_account() {
    let folder = folder("servers");
    let (services, asked) = services();
    let (app, window) = open();
    let shell = with_services(&app, &folder, &services.address);
    assert!(app.get_can_browse());

    app.invoke_go(Screen::Browser);
    assert!(app.get_waits().servers);
    shell.finish_jobs();
    let shown = app.get_servers();
    assert_eq!(shown.servers.row_count(), 50);
    assert!(shown.has_more);
    assert!(!app.get_waits().servers);
    let first = asked.recv().expect("a request");
    let protocol = encode_version(PROTOCOL);
    assert_eq!(
        first.path,
        format!("/v1/servers?page=0&protocol={protocol}")
    );
    assert!(!first.head.contains("authorization"), "{}", first.head);

    // The end of the list gets the next page, and the last one is the end.
    for rows in [100, SERVERS] {
        crate::screens::tests::shoot(&window, "servers-page", crate::screens::tests::BIG);
        crate::screens::tests::scroll(&window, 540.0, 500.0, -100_000.0);
        crate::screens::tests::shoot(&window, "servers-page", crate::screens::tests::BIG);
        shell.finish_jobs();
        assert_eq!(app.get_servers().servers.row_count(), rows);
    }
    assert!(!app.get_servers().has_more);

    // A star is seen here and on Home.
    app.invoke_star("192.0.2.7".into());
    let row = app.get_servers().servers.row_data(7).expect("a row");
    assert!(row.place.favorite);
    assert_eq!(app.get_favorites().row_count(), 1);

    // Only the answer to the last question counts.
    app.set_filter(Filter {
        name: "a&b".into(),
        every_version: true,
        ..Filter::default()
    });
    app.invoke_list_servers();
    shell.finish_jobs();
    assert_eq!(app.get_servers().servers.row_count(), 50);
    let last = asked.try_iter().last().expect("a request");
    assert_eq!(last.path, "/v1/servers?page=0&name=a%26b");

    // The services are gone now. The pages that are there stay, and no row of an old filter does.
    services.stop();
    app.invoke_more_servers();
    shell.finish_jobs();
    let shown = app.get_servers();
    assert_eq!(shown.trouble, ListTrouble::Offline);
    assert!(!shown.details.is_empty());
    assert_eq!(shown.servers.row_count(), 50);
    assert!(!app.get_waits().servers);
    app.invoke_list_servers();
    shell.finish_jobs();
    let shown = app.get_servers();
    assert_eq!(shown.trouble, ListTrouble::Offline);
    assert_eq!(shown.servers.row_count(), 0);
}

#[test]
fn an_address_in_the_open_is_refused_in_words() {
    let folder = folder("open-services");
    let (app, _window) = open();
    let shell = with_services(&app, &folder, "http://services.example.test");
    app.invoke_go(Screen::Browser);
    shell.finish_jobs();
    let shown = app.get_servers();
    assert_eq!(shown.trouble, ListTrouble::Refused);
    assert!(shown.details.contains("https://"), "{}", shown.details);
    // The settings keep what the launcher only reads.
    app.invoke_set_include_dumps(false);
    let content = fs::read_to_string(folder.join("config.toml")).expect("a file");
    assert!(content.contains("base_url = \"http://services.example.test\""));
}
