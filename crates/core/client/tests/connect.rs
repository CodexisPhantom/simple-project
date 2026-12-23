//! Joining a server over loopback QUIC, and every way in which it says no.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sixm_client_core::{ConnectError, ConnectState, connect};
use sixm_common::Tick;
use sixm_net::auth::{AdmissionMode, DevAuth, VerifiedIdentity};
use sixm_net::handshake::{ServerSettings, accept};
use sixm_net::{
    AdmissionPolicy, BuildId, CertificateVerifier, Listener, NetConfig, QuinnConnection,
    QuinnTransport, Rejection, ServerIdentity, SessionRegistry, Transport,
};
use sixm_proto::{Hello, PINNED_BITCODE_WIRE, PROTOCOL, ProtocolVersion};
use sixm_telemetry::VirtualClock;

const BUILD: BuildId = BuildId {
    timestamp: 7,
    hash: 8,
};

struct AnyCertificate;

impl CertificateVerifier for AnyCertificate {
    fn verify(&self, _: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

/// Decides by name.
struct Doorman;

impl AdmissionPolicy for Doorman {
    fn mode(&self) -> AdmissionMode {
        AdmissionMode::Developer
    }

    fn capacity(&self) -> Option<usize> {
        Some(8)
    }

    fn admit(&self, identity: &VerifiedIdentity, _: usize) -> Result<(), Rejection> {
        match identity.name.as_deref() {
            Some("banned") => Err(Rejection::Banned {
                reason: "griefing".to_owned(),
                expires_at: 0,
            }),
            Some("ninth") => Err(Rejection::Capacity { limit: 8 }),
            _ => Ok(()),
        }
    }
}

fn hello(name: &str) -> Hello {
    Hello {
        protocol: PROTOCOL,
        bitcode: PINNED_BITCODE_WIRE,
        client_version: 1,
        game_build_timestamp: BUILD.timestamp,
        game_build_hash: BUILD.hash,
        dev_name: Some(name.to_owned()),
        ticket: None,
    }
}

async fn listen() -> (Listener<QuinnConnection>, SocketAddr, QuinnTransport) {
    let certificate =
        rcgen::generate_simple_self_signed(vec!["sixm".to_owned()]).expect("a certificate");
    let identity = ServerIdentity::from_der(
        certificate.cert.der().to_vec(),
        certificate.signing_key.serialize_der(),
    );
    let listener = QuinnTransport::server(NetConfig::default(), identity)
        .expect("a server")
        .listen("127.0.0.1:0".parse().expect("loopback"))
        .await
        .expect("a port");
    let addr = listener.local_addr().expect("an address");
    let client = QuinnTransport::client(NetConfig::default(), Arc::new(AnyCertificate));
    (listener, addr, client.expect("a client"))
}

#[tokio::test]
async fn a_client_goes_by_what_the_welcome_says() {
    let (mut listener, addr, client) = listen().await;
    let registry = registry();
    let settings = ServerSettings {
        snapshot_hz: 15,
        n_ped: 40,
        n_vehicle: 9,
        interp_delay_ms: 120,
        ..ServerSettings::default()
    };
    let mut states = Vec::new();
    let hello = hello("ann");
    let (_accepted, joined) = tokio::join!(
        async {
            let conn = listener.accept().await.expect("a client");
            accept(&conn, &registry, &settings, || Tick(77)).await
        },
        connect(&client, addr, &hello, |state| states.push(state)),
    );
    let (_conn, joined) = joined.expect("admitted");
    let welcome = joined.welcome;
    assert_eq!((welcome.server_tick, welcome.tick_hz), (77, 30));
    assert_eq!((welcome.snapshot_hz, welcome.interp_delay_ms), (15, 120));
    assert_eq!((welcome.n_ped, welcome.n_vehicle), (40, 9));
    assert!(welcome.datagram_cap > 0);
    use ConnectState::{Connecting, Joined, Joining};
    assert_eq!(states, [Connecting, Joining, Joined]);
}

fn registry() -> Mutex<SessionRegistry> {
    Mutex::new(SessionRegistry::new(
        NetConfig::default(),
        Box::new(DevAuth::default()),
        Box::new(Doorman),
        Arc::new(VirtualClock::new(0, 0)),
    ))
}

#[tokio::test]
async fn every_refusal_is_its_own_error_and_has_the_message_of_the_server() {
    let old = ProtocolVersion {
        major: PROTOCOL.major + 1,
        ..PROTOCOL
    };
    type Check = fn(&ConnectError) -> bool;
    let refusals: [(Hello, Check, &str); 5] = [
        (
            Hello {
                protocol: old,
                ..hello("ann")
            },
            |error| matches!(error, ConnectError::ProtocolMismatch(_)),
            "protocol",
        ),
        (
            hello("ninth"),
            |error| matches!(error, ConnectError::Full(_)),
            "full",
        ),
        (
            Hello {
                game_build_hash: 9,
                ..hello("ann")
            },
            |error| matches!(error, ConnectError::BuildMismatch(_)),
            "build",
        ),
        (
            Hello {
                dev_name: None,
                ..hello("")
            },
            |error| matches!(error, ConnectError::NotAuthenticated(_)),
            "authentication",
        ),
        (
            hello("banned"),
            |error| matches!(error, ConnectError::Banned(_)),
            "banned",
        ),
    ];
    let (mut listener, addr, client) = listen().await;
    let registry = registry();
    let settings = ServerSettings {
        build: Some(BUILD),
        ..ServerSettings::default()
    };
    for (hello, is_expected, word) in refusals {
        let mut states = Vec::new();
        let (accepted, joined) = tokio::join!(
            async {
                let conn = listener.accept().await.expect("a client");
                accept(&conn, &registry, &settings, || Tick(0)).await
            },
            connect(&client, addr, &hello, |state| states.push(state)),
        );
        assert!(accepted.is_err());
        let Err(error) = joined else {
            panic!("admitted: {hello:?}");
        };
        assert!(is_expected(&error), "{error:?}");
        assert!(!error.is_retryable());
        assert!(error.to_string().contains(word), "{error}");
        assert_eq!(states.last(), Some(&ConnectState::Failed));
    }
}

#[tokio::test]
async fn a_server_that_is_not_there_can_be_tried_again() {
    let (listener, addr, _) = listen().await;
    drop(listener);
    let config = NetConfig {
        idle_timeout: Duration::from_millis(300),
        ..NetConfig::default()
    };
    let client = QuinnTransport::client(config, Arc::new(AnyCertificate)).expect("a client");
    let Err(error) = connect(&client, addr, &hello("ann"), |_| {}).await else {
        panic!("nobody is there");
    };
    assert!(error.is_retryable(), "{error}");
}
