//! A licensed server whose services go away, come back and take its license, against a stub of them.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sixm_net::{DevAuth, NetConfig, Rejection, SessionRegistry};
use sixm_proto::{Hello, PINNED_BITCODE_WIRE, PROTOCOL};
use sixm_security::listing::{
    Delist, Heartbeat, HeartbeatAck, LicenseState, Registered, Registration, SIGNATURE_HEADER,
    ServerStatus, read,
};
use sixm_security::services::{Change, LicenseEnd, ListedServer, ServicesClient, ServicesError};
use sixm_security::{
    Gate, KeyList, LicenseCertificate, LicenseClaims, LicenseFile, PublicKeySet, RegisteredKid,
    ServerIdentity, SigningKey, TicketClaims, Validity,
};
use sixm_telemetry::SystemClock;

const AUTH_KID: RegisteredKid = RegisteredKid(1);
const SERVER_ID: u128 = 0x2a;

/// What the stub knows of the one server.
struct Listing {
    is_listed: bool,
    license: LicenseState,
    last_sequence: u64,
    /// How often each kind of message came.
    calls: BTreeMap<&'static str, usize>,
    /// An answer instead of the real one: the status, a header line and the body.
    instead: Option<(u16, &'static str, &'static str)>,
}

impl Listing {
    fn count(&mut self, kind: &'static str, sequence: u64) {
        assert!(sequence > self.last_sequence, "{kind}");
        self.last_sequence = sequence;
        *self.calls.entry(kind).or_default() += 1;
    }

    fn answer(&mut self, path: &str, body: &[u8]) -> Vec<u8> {
        if path == "/v1/servers" {
            let message: Registration = read(body).expect("a registration");
            self.count("register", message.sequence);
            self.is_listed = true;
            let registered = Registered {
                server_id: SERVER_ID,
                next_interval_s: 30,
            };
            return registered.encode();
        }
        if path == format!("/v1/servers/{SERVER_ID:032x}/delist") {
            let message: Delist = read(body).expect("a delist");
            self.count("delist", message.sequence);
            self.is_listed = false;
            return Vec::new();
        }
        assert_eq!(path, format!("/v1/servers/{SERVER_ID:032x}/heartbeat"));
        let message: Heartbeat = read(body).expect("a heartbeat");
        self.count("heartbeat", message.sequence);
        let ack = HeartbeatAck {
            listed: self.is_listed,
            license: self.license,
            next_interval_s: 30,
            signing_keys: Some(KeyList::from_set(&keys())),
        };
        ack.encode()
    }
}

/// Services on a port of this machine, until they are dropped.
struct Stub {
    address: SocketAddr,
    is_over: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Stub {
    fn start(address: SocketAddr, listing: Arc<Mutex<Listing>>) -> Self {
        let listener = TcpListener::bind(address).expect("the port");
        let address = listener.local_addr().expect("address");
        let is_over = Arc::new(AtomicBool::new(false));
        let ends = Arc::clone(&is_over);
        let thread = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if ends.load(Ordering::Acquire) {
                    return;
                }
                answer(stream.expect("a request"), &listing);
            }
        });
        Self {
            address,
            is_over,
            thread: Some(thread),
        }
    }
}

impl Drop for Stub {
    fn drop(&mut self) {
        self.is_over.store(true, Ordering::Release);
        // Wakes it up.
        let _ = TcpStream::connect(self.address);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// One request for each connection.
fn answer(stream: TcpStream, listing: &Mutex<Listing>) {
    let mut reader = BufReader::new(stream);
    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).expect("a line");
        if line.trim().is_empty() {
            break;
        }
        lines.push(line.trim().to_lowercase());
    }
    let header = |name: &str| {
        let line = lines.iter().find_map(|line| line.strip_prefix(name));
        line.and_then(|value| value.strip_prefix(": "))
    };
    assert!(header(SIGNATURE_HEADER).is_some());
    let length = header("content-length").map_or(0, |length| length.parse().expect("a number"));
    let mut body = vec![0; length];
    reader.read_exact(&mut body).expect("the body");
    let path = lines[0].split(' ').nth(1).expect("a path").to_owned();

    let mut listing = listing.lock().expect("the listing");
    let (status, more, body) = match listing.instead {
        Some((status, more, body)) => (status, more, body.as_bytes().to_vec()),
        None => (200, "", listing.answer(&path, &body)),
    };
    let head = format!(
        "HTTP/1.1 {status} -\r\n{more}connection: close\r\ncontent-length: {}\r\n\r\n",
        body.len()
    );
    let mut stream = reader.into_inner();
    stream.write_all(head.as_bytes()).expect("written");
    stream.write_all(&body).expect("written");
}

fn services_key() -> SigningKey {
    SigningKey::from_seed(&[7; 32])
}

fn keys() -> PublicKeySet {
    let mut keys = PublicKeySet::new();
    keys.insert(AUTH_KID, services_key().public_key())
        .expect("a key");
    keys
}

fn status() -> ServerStatus {
    ServerStatus {
        players_online: 1,
        max_players: 64,
        tick_rate: 30,
        protocol_version: 1,
        address: "203.0.113.7:30120".to_owned(),
        region: "eu".to_owned(),
        tags: Vec::new(),
    }
}

fn license() -> LicenseFile {
    let identity = ServerIdentity::generate().expect("a key");
    let claims = LicenseClaims {
        kid: RegisteredKid(32_768),
        validity: Validity {
            issued_at: 0,
            expires_at: 1,
        },
        license: SERVER_ID,
        server_key: *identity.public_key().as_bytes(),
        max_players: 64,
    };
    LicenseFile {
        certificate: claims.encode(&services_key()),
        identity,
    }
}

/// A server, the services and what they know of it.
struct Scene {
    listing: Arc<Mutex<Listing>>,
    stub: Option<Stub>,
    server: ListedServer,
    own_key: [u8; 32],
}

impl Scene {
    fn new() -> Self {
        let listing = Arc::new(Mutex::new(Listing {
            is_listed: false,
            license: LicenseState::Active,
            last_sequence: 0,
            calls: BTreeMap::new(),
            instead: None,
        }));
        let stub = Stub::start(([127, 0, 0, 1], 0).into(), Arc::clone(&listing));
        let base_url = format!("http://{}", stub.address);
        let client = ServicesClient::new(&base_url, Duration::from_secs(5)).expect("a client");
        let license = license();
        let own_key = *license.identity.public_key().as_bytes();
        Self {
            listing,
            stub: Some(stub),
            server: ListedServer::new(client, license, "Test server".to_owned()),
            own_key,
        }
    }

    /// Sends one message: the seconds to the next one, and what changed.
    fn beat(&mut self) -> (u64, Option<Change>) {
        let beat = self.server.beat(&status());
        (beat.wait.as_secs(), beat.change)
    }

    fn calls(&self, kind: &str) -> usize {
        let listing = self.listing.lock().expect("the listing");
        listing.calls.get(kind).copied().unwrap_or(0)
    }

    fn change(&self, change: impl FnOnce(&mut Listing)) {
        change(&mut self.listing.lock().expect("the listing"));
    }

    /// A player with a fresh ticket.
    fn player(&self, account: u128) -> Hello {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.expect("a clock").as_secs();
        let claims = TicketClaims {
            kid: AUTH_KID,
            validity: Validity {
                issued_at: now,
                expires_at: now + 60,
            },
            nonce: account,
            account,
            session: 1,
            server_key: self.own_key,
        };
        Hello {
            protocol: PROTOCOL,
            bitcode: PINNED_BITCODE_WIRE,
            client_version: 1,
            game_build_timestamp: 0,
            game_build_hash: 0,
            dev_name: None,
            ticket: Some(claims.encode(&services_key()).to_vec()),
        }
    }
}

/// F6: nothing that happens to the services reaches who plays.
#[test]
fn an_outage_touches_nobody_and_the_server_comes_back() {
    let mut scene = Scene::new();
    let certificate = LicenseCertificate::new(64);
    let gate = Gate::licensed(certificate, keys(), scene.own_key, DevAuth::default());
    let mut sessions = SessionRegistry::new(
        NetConfig::default(),
        Box::new(gate.clone()),
        Box::new(gate),
        Arc::new(SystemClock),
    );
    let peer = SocketAddr::from(([203, 0, 113, 9], 5000));

    assert_eq!(scene.beat(), (30, Some(Change::Listed)));
    let first = sessions.try_admit(&scene.player(1), peer);
    let first = first.expect("admitted").session.id;
    assert_eq!(scene.beat(), (30, None));

    let address = scene.stub.take().expect("running").address;
    let (wait, change) = scene.beat();
    let is_gone = matches!(change, Some(Change::Failing(ServicesError::Unreachable(_))));
    assert!(is_gone, "{change:?}");
    assert_eq!(wait, 5);
    assert_eq!([scene.beat(), scene.beat()], [(15, None), (30, None)]);
    assert!(sessions.session(first).is_some());
    let second = sessions.try_admit(&scene.player(2), peer);
    assert!(second.is_ok(), "tickets need no services");

    // The sweep of the services took it off the list meanwhile.
    scene.change(|listing| listing.is_listed = false);
    scene.stub = Some(Stub::start(address, Arc::clone(&scene.listing)));
    assert_eq!(scene.beat(), (30, Some(Change::Listed)));
    assert_eq!(scene.calls("register"), 2);
    assert_eq!(sessions.len(), 2);
}

/// F5: whoever plays stays, and nobody new gets in with a ticket.
#[test]
fn a_revoked_license_ends_in_developer_mode() {
    let mut scene = Scene::new();
    let certificate = LicenseCertificate::new(64);
    let gate = Gate::licensed(certificate, keys(), scene.own_key, DevAuth::default());
    let mut sessions = SessionRegistry::new(
        NetConfig::default(),
        Box::new(gate.clone()),
        Box::new(gate.clone()),
        Arc::new(SystemClock),
    );
    let peer = SocketAddr::from(([203, 0, 113, 9], 5000));
    assert_eq!(scene.beat().1, Some(Change::Listed));
    for account in 1..=9 {
        let admitted = sessions.try_admit(&scene.player(account), peer);
        assert!(admitted.is_ok(), "{account}");
    }

    scene.change(|listing| listing.license = LicenseState::Revoked);
    assert_eq!(scene.beat().1, Some(Change::Ended(LicenseEnd::Revoked)));
    gate.end_license(8);
    assert_eq!(scene.server.delist(), Ok(()));
    assert_eq!(scene.calls("delist"), 1);
    assert_eq!(sessions.len(), 9);
    let ticket = sessions.try_admit(&scene.player(10), peer);
    assert_eq!(ticket.map(drop), Err(Rejection::Auth));
    let named = Hello {
        dev_name: Some("bot".to_owned()),
        ticket: None,
        ..scene.player(11)
    };
    let full = sessions.try_admit(&named, peer);
    assert_eq!(full.map(drop), Err(Rejection::Capacity { limit: 8 }));
}

#[test]
fn a_refusal_is_told_once_with_its_reason() {
    let mut scene = Scene::new();
    let fields = r#"{"error":"invalid_fields","fields":["name"]}"#;
    scene.change(|listing| listing.instead = Some((422, "", fields)));
    let (wait, change) = scene.beat();
    let Some(Change::Failing(error)) = change else {
        panic!("{change:?}");
    };
    assert_eq!(wait, 5);
    assert_eq!(
        error.to_string(),
        "the services answered 422 invalid_fields: name"
    );
    assert_eq!(scene.beat(), (15, None));

    // They say how long to wait, but not forever.
    let busy = |secs| Some((429, secs, r#"{"error":"rate_limited"}"#));
    scene.change(|listing| listing.instead = busy("retry-after: 40\r\n"));
    assert_eq!(scene.beat(), (40, None));
    scene.change(|listing| listing.instead = busy("retry-after: 86400\r\n"));
    assert_eq!(scene.beat(), (600, None));

    // Another server has the license.
    let inactive = r#"{"error":"license_inactive"}"#;
    scene.change(|listing| listing.instead = Some((403, "", inactive)));
    assert_eq!(scene.beat().1, Some(Change::Ended(LicenseEnd::Inactive)));
    // There is nothing to take off the list.
    assert_eq!(scene.server.delist(), Ok(()));
    assert_eq!(scene.calls("delist"), 0);
}
