use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;

use super::api::*;
use super::client::{ServicesClient, ServicesError};
use super::listed::Retry;
use crate::listing::{
    Delist, Heartbeat, HeartbeatAck, LicenseState, ListingMessage, MAX_HEARTBEAT_BYTES,
    MAX_REGISTRATION_BYTES, Registered, Registration, ServerStatus, read, seal,
};
use crate::token::license::LICENSE_CERTIFICATE_LEN;
use crate::{KeyList, PublicKeySet};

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
        r#"{"access_token":"a","access_expires_at":1,"refresh_token":"r"}"#,
    );
    same_json::<TicketRequest>(r#"{"server_key":"k"}"#);
    same_json::<TicketResponse>(r#"{"ticket":"t","expires_at":1}"#);
    same_json::<CertificateRequest>(r#"{"server_key":"k"}"#);
    same_json::<CertificateResponse>(r#"{"certificate":"c","expires_at":1}"#);
    same_json::<CertificateResponse>(r#"{"certificate":"c","expires_at":1,"previous_until":2}"#);

    // Everything as long as the services take it, in letters of four bytes.
    let longest = |chars| "\u{1F600}".repeat(chars);
    let status = ServerStatus {
        players_online: u16::MAX,
        max_players: u16::MAX,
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
        certificate: [0xff; LICENSE_CERTIFICATE_LEN],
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
    let ack = HeartbeatAck {
        listed: true,
        license: LicenseState::Active,
        next_interval_s: 30,
        signing_keys: Some(KeyList::from_set(PublicKeySet::embedded())),
    };
    assert_eq!(HeartbeatAck::decode(&ack.encode()), Ok(ack));
}
