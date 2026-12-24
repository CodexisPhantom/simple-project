use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::{io, thread};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::api::*;
use super::client::{ServicesClient, ServicesError};
use super::listed::Retry;
use super::session::{Session, Surroundings};
use super::store::{Kept, TokenStore};
use crate::listing::{
    Delist, Heartbeat, HeartbeatAck, ListingMessage, MAX_HEARTBEAT_BYTES, MAX_REGISTRATION_BYTES,
    Registered, Registration, ServerStatus, read, seal,
};
use crate::token::ticket::JOIN_TICKET_LEN;
use crate::{Accounts, KeyList, PublicKeySet, RegisteredKid, SigningKey};
use sixm_telemetry::VirtualClock;

#[test]
fn retry_schedule_is_5s_15s_interval() {
    let interval = Duration::from_secs(30);
    let mut retry = Retry::default();
    for _ in 0..2 {
        let waits: Vec<u64> = (0..4)
            .map(|_| retry.after_failure(interval).as_secs())
            .collect();
        assert_eq!(waits, [5, 15, 30, 30]);
        retry.after_success();
    }
}

#[test]
fn only_https_or_this_machine() {
    let client = |address| ServicesClient::new(address, Duration::from_secs(1)).map(drop);
    for good in [
        "https://services.example.test",
        "http://127.0.0.1:8080",
        "http://localhost:8080/",
        "http://[::1]:8080",
    ] {
        assert_eq!(client(good), Ok(()), "{good}");
    }
    for bad in [
        "http://services.example.test",
        "http://127.0.0.1.example.test",
        "http://localhost@services.example.test",
        "services.example.test",
        "ftp://localhost",
        "",
    ] {
        assert_eq!(client(bad), Err(ServicesError::Address), "{bad}");
    }
}

/// `body` comes out of the struct and goes into it.
fn same_json<T: Serialize + DeserializeOwned>(body: &str) {
    let read: T = serde_json::from_str(body).expect(body);
    assert_eq!(serde_json::to_string(&read).expect("JSON"), body);
}

/// `message` comes back from its signed form, whose size is given.
fn same_message<M: ListingMessage + PartialEq + std::fmt::Debug>(message: &M) -> usize {
    let (body, _) = seal(message, |_| [0; 64]);
    assert_eq!(read::<M>(&body).as_ref(), Ok(message));
    body.len()
}

#[test]
fn api_structs_round_trip() {
    same_json::<RegisterRequest>(r#"{"email":"a@b.c","password":"p","display_name":"n"}"#);
    same_json::<VerifyRequest>(r#"{"secret":"s"}"#);
    same_json::<LoginRequest>(r#"{"email":"a@b.c","password":"p"}"#);
    same_json::<RefreshRequest>(r#"{"refresh_token":"r"}"#);
    same_json::<TokensResponse>(
        r#"{"access_token":"a","access_expires_at":1,"access_expires_in":2,"refresh_token":"r","refresh_expires_at":3}"#,
    );
    same_json::<ResetMailRequest>(r#"{"email":"a@b.c"}"#);
    same_json::<ResetRequest>(r#"{"password":"p"}"#);
    same_json::<TicketRequest>(r#"{"server_key":"k"}"#);
    same_json::<TicketResponse>(r#"{"ticket":"t","expires_at":1}"#);

    // Everything as long as the services take it, in letters of four bytes.
    let longest = |chars| "\u{1F600}".repeat(chars);
    let status = ServerStatus {
        players_online: u16::MAX,
        max_players: u16::MAX,
        accounts: Accounts::Required,
        tick_rate: u8::MAX,
        protocol_version: u16::MAX,
        address: "a".repeat(64),
        region: "r".repeat(16),
        tags: vec!["t".repeat(16); 8],
    };
    let heartbeat = Heartbeat {
        server_id: u128::MAX,
        sequence: u64::MAX,
        status: status.clone(),
    };
    assert!(same_message(&heartbeat) <= MAX_HEARTBEAT_BYTES);
    let registration = Registration {
        sequence: u64::MAX,
        server_key: [0xff; 32],
        name: longest(64),
        info: "i".repeat(1024),
        status,
    };
    assert!(same_message(&registration) <= MAX_REGISTRATION_BYTES);
    same_message(&Delist {
        server_id: 1,
        sequence: 2,
    });

    let registered = Registered {
        server_id: 1,
        next_interval_s: 30,
    };
    assert_eq!(Registered::decode(&registered.encode()), Ok(registered));
    let mut keys = PublicKeySet::new();
    let key = SigningKey::from_seed(&[1; 32]).public_key();
    keys.insert(RegisteredKid(1), key).expect("a new kid");
    let ack = HeartbeatAck {
        listed: true,
        next_interval_s: 30,
        signing_keys: Some(KeyList::from_set(&keys)),
    };
    assert_eq!(HeartbeatAck::decode(&ack.encode()), Ok(ack));
}

#[derive(Default)]
struct Memory(Mutex<Option<Kept>>);

impl Memory {
    fn token(&self) -> Option<String> {
        let kept = self.0.lock().expect("the store");
        kept.as_ref().map(|it| it.refresh_token.to_string())
    }
}

impl TokenStore for Memory {
    fn load(&self) -> io::Result<Option<Kept>> {
        Ok(self.0.lock().expect("the store").clone())
    }

    fn save(&self, kept: &Kept) -> io::Result<()> {
        *self.0.lock().expect("the store") = Some(kept.clone());
        Ok(())
    }

    fn clear(&self) -> io::Result<()> {
        *self.0.lock().expect("the store") = None;
        Ok(())
    }
}

/// Services that know one player: every pair of tokens has the next number, and only the last one is
/// good. The path of each request comes out of the channel.
fn player_services() -> (ServicesClient, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    let (send, asked) = channel();
    thread::spawn(move || {
        let mut number = 0;
        for stream in listener.incoming() {
            let mut stream = stream.expect("a client");
            let mut reader = BufReader::new(stream.try_clone().expect("the same one"));
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") && reader.read_line(&mut head).expect("a line") > 0 {}
            let length = head.to_lowercase();
            let length = length.split("content-length: ").nth(1);
            let length = length.map_or(0, |it| it.lines().next().unwrap().parse().unwrap());
            let mut body = vec![0; length];
            reader.read_exact(&mut body).expect("a body");
            let body = String::from_utf8(body).expect("text");
            let path = head.split(' ').nth(1).expect("a path").to_owned();
            let is_old = path.ends_with("/refresh") && !body.contains(&format!("\"r{number}\""));
            let (status, answer) = if is_old {
                (401, r#"{"error":"invalid_token"}"#.to_owned())
            } else if path.ends_with("/revoke") {
                assert!(head.contains(&format!("Bearer a{number}\r\n")), "{head}");
                (200, String::new())
            } else if path == "/v1/account" {
                assert!(head.starts_with("DELETE "), "{head}");
                assert!(head.contains(&format!("Bearer a{number}\r\n")), "{head}");
                (200, r#"{"recoverable_until":99}"#.to_owned())
            } else if path.ends_with("/join-tickets") {
                // They do not take the first one, although its time is not over.
                if number == 1 || !head.contains(&format!("Bearer a{number}\r\n")) {
                    (401, r#"{"error":"invalid_token"}"#.to_owned())
                } else {
                    let answer = TicketResponse {
                        ticket: URL_SAFE_NO_PAD.encode([7; JOIN_TICKET_LEN]),
                        expires_at: 0,
                    };
                    (200, serde_json::to_string(&answer).expect("JSON"))
                }
            } else {
                number += 1;
                let tokens = TokensResponse {
                    access_token: format!("a{number}"),
                    access_expires_at: 0,
                    access_expires_in: 900,
                    refresh_token: format!("r{number}"),
                    refresh_expires_at: 77,
                };
                (200, serde_json::to_string(&tokens).expect("JSON"))
            };
            let length = answer.len();
            let answer = format!(
                "HTTP/1.1 {status} x\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{answer}"
            );
            // Before the answer: whoever has it may look at once.
            if send.send(path).is_err() {
                return;
            }
            stream.write_all(answer.as_bytes()).expect("sent");
        }
    });
    let client = ServicesClient::new(&address, Duration::from_secs(5)).expect("a client");
    (client, asked)
}

/// The token has 301, 300 and 299 seconds left. The clock on the wall says 1970 all the time.
#[test]
fn refresh_before_expiry() {
    const SECOND: i64 = 1_000_000;
    let (client, asked) = player_services();
    let store = Arc::new(Memory::default());
    let clock = Arc::new(VirtualClock::new(5 * SECOND, 0));
    let around = Surroundings {
        client,
        store: store.clone(),
        clock: clock.clone(),
    };
    let mut session = Session::login(around, "a@b.c", "p").expect("logged in");
    assert_eq!(store.token().as_deref(), Some("r1"));
    assert_eq!((session.email(), session.expires_at()), ("a@b.c", 77));
    assert!(session.is_kept());

    for (passed, token) in [(599, "a1"), (1, "a2"), (1, "a2")] {
        clock.advance(passed * SECOND);
        assert_eq!(session.access_token(), Ok(token));
    }
    assert_eq!(store.token().as_deref(), Some("r2"));
    let asked: Vec<_> = asked.try_iter().collect();
    assert_eq!(asked, ["/v1/sessions", "/v1/sessions/refresh"]);
}

#[test]
fn a_ticket_is_asked_for_once_more_with_a_new_token() {
    let (client, asked) = player_services();
    let store = Arc::new(Memory::default());
    let around = Surroundings {
        client,
        store: store.clone(),
        clock: Arc::new(VirtualClock::new(0, 0)),
    };
    let mut session = Session::login(around.clone(), "a@b.c", "p").expect("logged in");
    for _ in 0..2 {
        assert_eq!(session.join_ticket(&[1; 32]), Ok([7; JOIN_TICKET_LEN]));
    }
    assert_eq!(store.token().as_deref(), Some("r2"));
    let paths: Vec<_> = asked.try_iter().collect();
    let ticket = "/v1/join-tickets";
    let expected = [
        "/v1/sessions",
        ticket,
        "/v1/sessions/refresh",
        ticket,
        ticket,
    ];
    assert_eq!(paths, expected);

    // The session is over for the services.
    let mut session = Session::login(around.clone(), "a@b.c", "p").expect("logged in");
    around.client.login("a@b.c", "p").expect("somebody else");
    let error = session.join_ticket(&[1; 32]).expect_err("over");
    assert!(matches!(error, ServicesError::Refused { status: 401, .. }));
    assert_eq!(store.token(), None);
}

#[test]
fn a_deleted_account_leaves_no_session_behind() {
    let (client, asked) = player_services();
    let store = Arc::new(Memory::default());
    let around = Surroundings {
        client,
        store: store.clone(),
        clock: Arc::new(VirtualClock::new(0, 0)),
    };
    let mut session = Session::login(around, "a@b.c", "p").expect("logged in");
    assert_eq!(session.delete_account(), Ok(99));
    assert_eq!(store.token(), None);
    let paths: Vec<_> = asked.try_iter().collect();
    assert_eq!(paths, ["/v1/sessions", "/v1/account"], "no logout");
}

#[test]
fn a_session_goes_on_in_the_next_run_until_it_is_over() {
    let (client, _asked) = player_services();
    let store = Arc::new(Memory::default());
    let around = |client: &ServicesClient| Surroundings {
        client: client.clone(),
        store: store.clone(),
        clock: Arc::new(VirtualClock::new(0, 0)),
    };
    drop(Session::login(around(&client), "a@b.c", "p").expect("logged in"));
    let kept = store.load().expect("a store").expect("a session");
    let resumed = Session::resume(around(&client), &kept).expect("the same one");
    assert_eq!(resumed.email(), "a@b.c");
    assert_eq!(store.token().as_deref(), Some("r2"));

    // Nobody answers: that says nothing about the session.
    let gone = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = format!("http://{}", gone.local_addr().expect("an address"));
    drop(gone);
    let nobody = ServicesClient::new(&address, Duration::from_secs(1)).expect("a client");
    let kept = store.load().expect("a store").expect("a session");
    let error = Session::resume(around(&nobody), &kept).expect_err("nobody");
    assert!(matches!(error, ServicesError::Unreachable(_)), "{error}");
    assert_eq!(store.token().as_deref(), Some("r2"));

    let mut resumed = Session::resume(around(&client), &kept).expect("the same one");
    assert_eq!(resumed.logout(), Ok(()));
    assert_eq!(store.token(), None);

    // The services do not know this one any more.
    store.save(&kept).expect("saved");
    let error = Session::resume(around(&client), &kept).expect_err("used up");
    assert!(matches!(error, ServicesError::Refused { status: 401, .. }));
    assert_eq!(store.token(), None);
}
