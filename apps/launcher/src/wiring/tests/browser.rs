//! The list of servers, from services that listen on this machine.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::mpsc::{Receiver, channel};
use std::thread;

use sixm_proto::{PROTOCOL, encode_version};
use sixm_security::listing::{LISTINGS_PER_PAGE, Listing, ListingPage};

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
        last_seen: 0,
    }
}

/// Answers `requests` requests and is gone. Sends the head of every one.
fn services(requests: usize) -> (String, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    let (send, asked) = channel();
    thread::spawn(move || {
        for _ in 0..requests {
            let (stream, _) = listener.accept().expect("a launcher");
            let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
            let head: Vec<_> = lines.by_ref().take_while(|it| !it.is_empty()).collect();
            let page = head[0].split_once("page=").expect("a page").1;
            let page: usize = page.split([' ', '&']).next().unwrap().parse().unwrap();
            let first = page * LISTINGS_PER_PAGE;
            let body = ListingPage {
                servers: (first..SERVERS.min(first + LISTINGS_PER_PAGE))
                    .map(server)
                    .collect(),
                has_more: first + LISTINGS_PER_PAGE < SERVERS,
            };
            let body = body.encode();
            let head_of_answer = format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            (&stream)
                .write_all(&[head_of_answer.as_bytes(), &body].concat())
                .expect("sent");
            send.send(head.join("\n").to_lowercase())
                .expect("the test runs");
        }
    });
    (address, asked)
}

fn with_services(app: &App, folder: &Path, address: &str) -> Rc<Shell> {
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
    let (address, asked) = services(4);
    let (app, window) = open();
    let shell = with_services(&app, &folder, &address);
    assert!(app.get_can_browse());

    app.invoke_go(Screen::Browser);
    assert!(app.get_waits().servers);
    shell.finish_jobs();
    let shown = app.get_servers();
    assert_eq!(shown.servers.row_count(), 50);
    assert!(shown.has_more);
    assert!(!app.get_waits().servers);
    let head = asked.recv().expect("a request");
    let protocol = encode_version(PROTOCOL);
    assert!(
        head.starts_with(&format!("get /v1/servers?page=0&protocol={protocol} ")),
        "{head}"
    );
    assert!(!head.contains("authorization"), "{head}");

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
    let last = asked.iter().take(3).last().expect("a request");
    assert!(last.starts_with("get /v1/servers?page=0&name=a%26b "));

    // The services are gone now. The pages that are there stay, and no row of an old filter does.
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
