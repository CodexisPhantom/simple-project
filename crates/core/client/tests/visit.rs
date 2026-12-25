//! A stay on a server: who is trusted, and what is told on the way.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sixm_client_core::{Joins, News, Play, play, visit};
use sixm_common::Tick;
use sixm_game_api::fake::FakeGame;
use sixm_game_api::{ModelKey, Vec3};
use sixm_net::auth::{DevAuth, VerifiedIdentity};
use sixm_net::handshake::{ServerSettings, accept};
use sixm_net::identity::{Fingerprint, PinStore, ServerAddress};
use sixm_net::{
    AdmissionPolicy, ConnectionLike, Listener, NetConfig, QuinnConnection, QuinnTransport,
    Rejection, ServerIdentity, SessionRegistry, Transport,
};
use sixm_proto::{Hello, PINNED_BITCODE_WIRE, PROTOCOL};
use sixm_telemetry::VirtualClock;
use sixm_telemetry::metrics::Registry;
use tokio::time::timeout;

struct OpenDoor;

impl AdmissionPolicy for OpenDoor {
    fn capacity(&self) -> Option<usize> {
        Some(8)
    }

    fn admit(&self, _: &VerifiedIdentity, _: usize) -> Result<(), Rejection> {
        Ok(())
    }
}

fn hello() -> Hello {
    Hello {
        protocol: PROTOCOL,
        bitcode: PINNED_BITCODE_WIRE,
        client_version: 0,
        game_build_timestamp: 7,
        game_build_hash: 8,
        dev_name: Some("ann".to_owned()),
        ticket: None,
    }
}

/// A server, the address the player typed, and its key.
async fn listen() -> (Listener<QuinnConnection>, ServerAddress, Fingerprint) {
    let certificate =
        rcgen::generate_simple_self_signed(vec!["sixm".to_owned()]).expect("a certificate");
    let der = certificate.cert.der().to_vec();
    let key = Fingerprint::of_certificate(&der).expect("a key");
    let identity = ServerIdentity::from_der(der, certificate.signing_key.serialize_der());
    let listener = QuinnTransport::server(NetConfig::default(), identity)
        .expect("a server")
        .listen("127.0.0.1:0".parse().expect("loopback"))
        .await
        .expect("a port");
    let addr: SocketAddr = listener.local_addr().expect("an address");
    let server = ServerAddress::new("127.0.0.1", addr.port()).expect("a host");
    (listener, server, key)
}

/// The two sides of a game that runs no frame. The session lasts while the second one is there.
fn still_game() -> (Joins, Play) {
    still_game_in(std::env::temp_dir().join(format!("sixm-visit-{}", std::process::id())))
}

fn still_game_in(root: PathBuf) -> (Joins, Play) {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let at = Vec3::default();
    let game = Arc::new(FakeGame::new(Arc::clone(&clock) as _, ModelKey(0), at));
    play(clock, &Registry::new(), game, Vec::new(), root).expect("new metrics")
}

/// Admits the next client that trusts the server, and sends it away again.
async fn serve(listener: &mut Listener<QuinnConnection>) {
    let registry = Mutex::new(SessionRegistry::new(
        NetConfig::default(),
        Box::new(DevAuth),
        Box::new(OpenDoor),
        Arc::new(VirtualClock::new(0, 0)),
    ));
    let conn = listener.accept().await.expect("a client");
    let settings = ServerSettings::default();
    let _accepted = accept(&conn, &registry, &settings, || Tick(1)).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    conn.close_with(0, "good night");
}

fn pins_file(tag: &str) -> PathBuf {
    let name = format!("sixm-visit-{tag}-{}.txt", std::process::id());
    let file = std::env::temp_dir().join(name);
    let _ = std::fs::remove_file(&file);
    file
}

fn pinned(server: &ServerAddress, key: Fingerprint) -> String {
    let mut store = PinStore::default();
    store.pin(server.clone(), key, 0).expect("a new pin");
    store.to_string()
}

#[tokio::test]
async fn a_new_server_is_joined_once_the_user_has_confirmed_its_key() {
    let (mut listener, server, key) = listen().await;
    let pins = pins_file("new");
    let (joins, _game) = still_game();
    let mut told = Vec::new();
    let hello = || Some(hello());
    let confirm = |news: News| {
        if let News::Refused(trouble) = &news {
            assert_eq!((trouble.code, trouble.key), ("new-server", Some(key)));
            std::fs::write(&pins, pinned(&server, key)).expect("the pins");
        }
        told.push(news);
    };
    let both = async {
        tokio::join!(
            visit(&server, hello, &pins, &joins, confirm),
            serve(&mut listener)
        )
    };
    timeout(Duration::from_secs(20), both)
        .await
        .expect("an end");
    let [
        News::Connecting,
        News::Refused(_),
        News::Connecting,
        News::Connected,
        News::Ended(end),
    ] = &told[..]
    else {
        panic!("{told:?}");
    };
    assert_eq!((end.code, end.message.as_str()), ("ended", "good night"));
    let _ = std::fs::remove_file(&pins);
}

#[tokio::test]
async fn a_server_with_another_key_than_before_is_the_end() {
    let (_listener, server, _) = listen().await;
    let pins = pins_file("changed");
    let before = Fingerprint::from_bytes([7; 32]);
    std::fs::write(&pins, pinned(&server, before)).expect("the pins");
    let (joins, _game) = still_game();
    let mut told = Vec::new();
    let hello = || Some(hello());
    let visit = visit(&server, hello, &pins, &joins, |news| told.push(news));
    timeout(Duration::from_secs(20), visit)
        .await
        .expect("an end");
    let [News::Connecting, News::Refused(trouble)] = &told[..] else {
        panic!("{told:?}");
    };
    assert_eq!((trouble.code, trouble.key), ("changed-server", None));
    assert!(trouble.message.contains(&before.to_string()));
    let _ = std::fs::remove_file(&pins);
}

#[tokio::test]
async fn a_file_of_known_servers_that_cannot_be_read_trusts_nobody() {
    let (_listener, server, _) = listen().await;
    let pins = pins_file("broken");
    std::fs::write(&pins, "not a pin\n").expect("the pins");
    let (joins, _game) = still_game();
    let mut told = Vec::new();
    let hello = || Some(hello());
    visit(&server, hello, &pins, &joins, |news| told.push(news)).await;
    let [News::Connecting, News::Refused(trouble)] = &told[..] else {
        panic!("{told:?}");
    };
    assert_eq!((trouble.code, trouble.key), ("known-servers", None));
    let _ = std::fs::remove_file(&pins);
}

#[tokio::test]
async fn an_old_ticket_is_told_once_and_the_next_one_goes_to_the_server() {
    let (mut listener, server, key) = listen().await;
    let pins = pins_file("ticket");
    std::fs::write(&pins, pinned(&server, key)).expect("the pins");
    let (joins, _game) = still_game();
    let mut told = Vec::new();
    let mut looks = 0;
    let next = || {
        looks += 1;
        (looks > 3).then(hello)
    };
    let both = async {
        tokio::join!(
            visit(&server, next, &pins, &joins, |news| told.push(news)),
            serve(&mut listener)
        )
    };
    timeout(Duration::from_secs(20), both)
        .await
        .expect("an end");
    let [
        News::Refused(old),
        News::Connecting,
        News::Connected,
        News::Ended(_),
    ] = &told[..]
    else {
        panic!("{told:?}");
    };
    assert_eq!((old.code, old.key), ("ticket_expired", None));
    let _ = std::fs::remove_file(&pins);
}

#[tokio::test]
async fn a_list_of_trusted_publishers_that_cannot_be_read_ends_the_session() {
    let (mut listener, server, key) = listen().await;
    let pins = pins_file("publishers");
    std::fs::write(&pins, pinned(&server, key)).expect("the pins");
    let root = std::env::temp_dir().join(format!("sixm-publishers-{}", std::process::id()));
    std::fs::create_dir_all(root.join("trust")).expect("a folder");
    std::fs::write(root.join("trust").join("publishers.toml"), "[[publisher]").expect("written");
    let (joins, _game) = still_game_in(root.clone());
    let mut told = Vec::new();
    let visit = visit(
        &server,
        || Some(hello()),
        &pins,
        &joins,
        |news| told.push(news),
    );
    let both = async { tokio::join!(visit, serve(&mut listener)) };
    timeout(Duration::from_secs(20), both)
        .await
        .expect("an end");
    let [News::Connecting, News::Connected, News::Ended(end)] = &told[..] else {
        panic!("{told:?}");
    };
    assert_eq!(end.code, "known-servers");
    assert!(end.message.contains("publishers.toml"), "{}", end.message);
    let _ = std::fs::remove_file(&pins);
    let _ = std::fs::remove_dir_all(&root);
}
