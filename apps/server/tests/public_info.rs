//! What the real server says of itself to anybody who asks, and what it refuses to start with.

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::Command;
use std::time::Duration;

use common::client::Client;
use common::{Server, write};
use sixm_security::services::info;
use sixm_security::{Accounts, ServerIdentity};

const SETTINGS: &str = "[server]\nname = \"Nights\"\ndescription = \"Slow \\\"cars\\\" only\"\n\
                        tags = [\"rp\"]\nmax_players = 3\naccounts = \"optional\"\n";

/// The whole answer to `request`.
fn answer(address: &str, request: &str) -> String {
    let mut stream = TcpStream::connect(address).expect("it listens");
    let patience = Some(Duration::from_secs(10));
    stream.set_read_timeout(patience).expect("a time limit");
    stream.write_all(request.as_bytes()).expect("sent");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).expect("an answer");
    answer
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn anybody_may_ask_what_the_server_is() {
    let server = Server::with_settings("info", SETTINGS);
    let address = server.address();
    server.logs("says what this server is");
    let ask = || {
        let address = address.parse::<std::net::SocketAddr>().expect("an address");
        let address = sixm_security::ServerAddress::new(&address.ip().to_string(), address.port());
        info::ask(&address.expect("a server"), Duration::from_secs(10)).expect("an answer")
    };
    let said = ask();
    assert_eq!(said.name, "Nights");
    assert_eq!(said.description, "Slow \"cars\" only");
    assert_eq!(said.tags, ["rp"]);
    // Nothing says how to check an account, so this server takes none.
    assert_eq!(said.accounts, Accounts::Off);
    assert_eq!((said.players_online, said.max_players), (0, 3));
    let identity = ServerIdentity::load_or_create(&server.folder.join("server-identity.toml"));
    let key = *identity.expect("its key").public_key().as_bytes();
    assert_eq!(said.key(), Some(key));

    let _ann = Client::join(&address, "ann").await;
    assert_eq!(ask().players_online, 1);
    let _bob = Client::join(&address, "bob").await;
    let _carl = Client::join(&address, "carl").await;
    let full = Client::greet(&address, Some("eve"), None).await.err();
    assert!(full.is_some(), "a fourth player on a server for three");

    let page = answer(&address, "GET /info.json?x=1 HTTP/1.1\r\nhost: a\r\n\r\n");
    assert!(page.starts_with("HTTP/1.1 200 "), "{page}");
    assert!(
        page.contains("\r\naccess-control-allow-origin: *\r\n"),
        "{page}"
    );
    for (request, status) in [
        ("GET /server-identity.toml HTTP/1.1\r\n\r\n", "404"),
        ("GET /../server-identity.toml HTTP/1.1\r\n\r\n", "404"),
        ("POST /info.json HTTP/1.1\r\n\r\n", "405"),
        ("\r\n\r\n", "405"),
    ] {
        let page = answer(&address, request);
        assert!(page.starts_with(&format!("HTTP/1.1 {status} ")), "{page}");
    }
}

#[test]
fn it_says_whether_anything_installed_has_a_page() {
    let mut server = Server::with("info-pages", |folder| write(folder, "db", "", ""));
    let address: std::net::SocketAddr = server.address().parse().expect("an address");
    server.logs("says what this server is");
    let address = sixm_security::ServerAddress::new(&address.ip().to_string(), address.port());
    let address = address.expect("a server");
    let pages = || {
        let said = info::ask(&address, Duration::from_secs(10));
        said.expect("an answer").pages
    };
    assert_eq!(pages(), Some(false));

    // Added while the server runs, and not started: the next command reads it.
    let page = "ui_page = \"ui/index.html\"";
    write(&server.folder, "hud", page, "");
    let ui = server.folder.join("resources/hud/ui");
    std::fs::create_dir_all(&ui).expect("a folder");
    std::fs::write(ui.join("index.html"), "<p>hud</p>").expect("a page");
    server.answers("stop hud", "`hud` does not run");
    assert_eq!(pages(), Some(true));
}

#[test]
fn the_operator_can_keep_quiet() {
    let server = Server::with_settings("info-off", "[server]\npublic_info = false\n");
    assert!(TcpStream::connect(server.address()).is_err());
}

#[test]
fn a_mistake_in_the_settings_stops_the_start() {
    let folder = std::env::temp_dir().join(format!("sixm-wrong-settings-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    let config = folder.join(common::CONFIG);
    let start = |settings: &str| {
        std::fs::write(
            &config,
            format!("[net]\nbind = \"127.0.0.1:0\"\n{settings}"),
        )
        .expect("written");
        let ended = Command::new(env!("CARGO_BIN_EXE_sixm-server"))
            .args(["--config".as_ref(), config.as_os_str()])
            .env("SIXM_LOG_DIR", folder.join("logs"))
            .output();
        let ended = ended.expect("it runs");
        assert!(!ended.status.success());
        String::from_utf8_lossy(&ended.stderr).into_owned()
    };
    let said = start("[server]\nmax_players = 0\n");
    assert!(
        said.contains("[server] max_players must be at least 1"),
        "{said}"
    );
    let said = start("max_half_open_per_ip = 0\n");
    assert!(said.contains("max_half_open_per_ip"), "{said}");
    let said = start("[server]\nname = \"\"\n");
    assert!(said.contains("[server] name must have"), "{said}");
    std::fs::write(folder.join("server-identity.toml"), "identity_key = \"\"\n").expect("written");
    let said = start("");
    assert!(said.contains("there is no key in it"), "{said}");
    let _ = std::fs::remove_dir_all(&folder);
}
