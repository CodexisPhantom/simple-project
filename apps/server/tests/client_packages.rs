//! A package from the folder of the real server to the scripts of a client (scripting.md §4.6).

mod common;

use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use common::Server;
use common::client::Client;
use sixm_proto::{AdvertisedResource, ControlMessage, TransferFailReason, TransferFailure};
use sixm_resources::store::cache::Cache;
use sixm_resources::{Backend, ClientPackage, ClientTrust, Config, Fetched, Session, Tier, fetch};
use sixm_scripting::api::*;
use sixm_scripting::{Config as ScriptConfig, LuaHost, ScriptBackend};
use sixm_security::Fingerprint;
use sixm_security::ResourceMode;
use sixm_telemetry::SystemClock;

struct World;
impl Convars for World {}
impl Entities for World {}
impl Kvp for World {}
impl Players for World {}
impl ServerEntities for World {}
impl Ui for World {}

const MANIFEST: &str = "manifest_version = 1\nname = \"phone\"\nversion = \"1.0.0\"\n\
    server_scripts = [\"server.lua\"]\nclient_scripts = [\"client.lua\"]\n\
    files = [\"contacts.json\"]\n[[exports]]\nname = \"contacts\"\nside = \"client\"\n\
    returns = \"string\"\n[limits]\ncpu_ms_per_tick = 200\n";
const CLIENT: &str = "exports('contacts', function()
    return LoadResourceFile('contacts.json')
end)";

fn write(folder: &std::path::Path, contacts: &str) {
    let folder = folder.join("resources/phone");
    std::fs::create_dir_all(&folder).expect("a folder");
    for (path, text) in [
        ("resource.toml", MANIFEST),
        ("server.lua", "print('only here')"),
        ("client.lua", CLIENT),
        ("contacts.json", contacts),
    ] {
        std::fs::write(folder.join(path), text).expect("written");
    }
}

/// The pages of the next package the server speaks of.
async fn advertised(client: &mut Client) -> Vec<AdvertisedResource> {
    let mut pages = Vec::new();
    loop {
        if let ControlMessage::ResourceAdvertisement(page) = client.hear().await {
            let is_last = page.part == page.parts;
            pages.push(*page);
            if is_last {
                return pages;
            }
        }
    }
}

/// The thread of the game: it ticks the scripts, and starts what is ready when it gets to it. It is
/// no thread of the network, so nothing it does can wait for the transfer.
fn game(ready: Receiver<ClientPackage>) -> Vec<String> {
    assert!(tokio::runtime::Handle::try_current().is_err());
    let config = ScriptConfig {
        cpu_deadline_client: Duration::from_secs(20),
        slice_client: Duration::from_secs(20),
        ..ScriptConfig::default()
    };
    let mut host = LuaHost::client(config, Arc::new(SystemClock), Arc::new(World));
    let mut contacts = Vec::new();
    let mut runs = None;
    loop {
        match ready.recv_timeout(Duration::from_millis(5)) {
            Ok(ClientPackage {
                package,
                capabilities,
                tier,
            }) => {
                // The server is in developer mode, and the player is not.
                assert_eq!(tier, Tier::Server);
                if let Some(before) = runs.take() {
                    Backend::stop(&mut host, before);
                }
                let started = Backend::start(&mut host, &package, capabilities);
                let id = started.expect("it starts");
                runs = Some(id);
                let said = host.call_export(id, "contacts", Payload { fields: Vec::new() });
                let said = said.expect("an answer");
                contacts.push(format!("{said:?}"));
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => drop(host.tick()),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return contacts,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_client_side_of_a_resource_runs_on_a_client() {
    let mut server = Server::with("packages", |folder| write(folder, "[\"ann\"]"));
    server.answers("ensure phone", "phone 1.0.0 started");
    let mut client = Client::join(&server.address(), "ann").await;

    let config = Config::for_root(server.folder.join("player"));
    let cache = Cache::open(&config, Arc::new(SystemClock)).expect("a cache");
    let session = Session {
        id: client.session,
        server: Fingerprint::from_bytes([0; 32]),
        trust: ClientTrust::default(),
        mode: ResourceMode::Strict,
        config,
    };
    let (adverts, heard) = tokio::sync::mpsc::channel(16);
    let (out, mut fetched) = tokio::sync::mpsc::channel(16);
    let cache = Arc::new(Mutex::new(cache));
    tokio::spawn(fetch(client.connection(), session, cache, heard, out));
    let (to_game, ready) = channel();
    let game = thread::spawn(move || game(ready));

    let mut digests = Vec::new();
    for contacts in ["", "[\"ann\", \"bob\"]"] {
        // The second time somebody changed the resource, and the players stay.
        if !contacts.is_empty() {
            write(&server.folder, contacts);
            server.answers("restart phone", "phone 1.0.0 started");
        }
        for page in advertised(&mut client).await {
            digests.push(page.package_digest);
            assert!(page.files.iter().all(|file| file.path != "server.lua"));
            adverts.send(page).await.expect("it listens");
        }
        loop {
            match fetched.recv().await.expect("it goes on") {
                Fetched::Tell(message) => client.send(&message).await,
                Fetched::Ready(package) => break to_game.send(package).expect("a game"),
                Fetched::Failed(failure) => panic!("{failure}"),
            }
        }
    }
    drop(to_game);
    let contacts = game.join().expect("no panic");
    assert_eq!(contacts.len(), 2);
    assert!(
        contacts[0].contains("ann") && !contacts[0].contains("bob"),
        "{contacts:?}"
    );
    assert!(contacts[1].contains("bob"), "{contacts:?}");

    // The operator learns who does without it, and why. The name is the server's, whatever the
    // client calls it.
    let failed = |digest| {
        ControlMessage::ResourceTransferFailed(Box::new(TransferFailure {
            resource: "x".to_owned(),
            digest,
            file: Some("no such file".to_owned()),
            reason: TransferFailReason::Truncated,
        }))
    };
    client.send(&failed(digests[1])).await;
    let log = server.logs("a client does without phone 1.0.0");
    assert!(
        log.contains("it stopped coming before it was complete"),
        "{log}"
    );
    assert!(!log.contains("no such file"));
}

/// One client that joins, and fetches the package it is told of until it is ready.
async fn download(mut client: Client, root: std::path::PathBuf) {
    let config = Config::for_root(root);
    let cache = Cache::open(&config, Arc::new(SystemClock)).expect("a cache");
    let session = Session {
        id: client.session,
        server: Fingerprint::from_bytes([0; 32]),
        trust: ClientTrust::default(),
        mode: ResourceMode::Strict,
        config,
    };
    let (adverts, heard) = tokio::sync::mpsc::channel(16);
    let (out, mut fetched) = tokio::sync::mpsc::channel(16);
    let cache = Arc::new(Mutex::new(cache));
    tokio::spawn(fetch(client.connection(), session, cache, heard, out));
    for page in advertised(&mut client).await {
        adverts.send(page).await.expect("it listens");
    }
    loop {
        match fetched.recv().await.expect("it goes on") {
            Fetched::Tell(message) => client.send(&message).await,
            Fetched::Ready(_) => return,
            Fetched::Failed(failure) => panic!("{failure}"),
        }
    }
}

/// The server carries its connections on two threads unless told otherwise, also while all of them
/// download at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_clients_get_a_package_at_once() {
    const CLIENTS: usize = 32;
    let contacts = format!("[\"{}\"]", "a".repeat(1 << 20));
    let settings = "connections_per_minute_per_ip = 1000\n";
    let mut server = Server::run("many-packages", &[], settings, |folder| {
        write(folder, &contacts)
    });
    server.answers("ensure phone", "phone 1.0.0 started");
    let mut clients = Vec::new();
    for number in 0..CLIENTS {
        let client = Client::join(&server.address(), &format!("player-{number}")).await;
        clients.push((client, server.folder.join(format!("player-{number}"))));
    }
    let mut downloads = tokio::task::JoinSet::new();
    for (client, root) in clients {
        downloads.spawn(download(client, root));
    }
    while let Some(done) = downloads.join_next().await {
        done.expect("the package arrived");
    }
}
