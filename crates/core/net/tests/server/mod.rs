//! A server on loopback QUIC with eight slots, and what a client does with it.
#![allow(
    dead_code,
    reason = "each test program uses the part of it that it needs"
)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sixm_common::Tick;
use sixm_net::auth::{AdmissionMode, DevAuth, VerifiedIdentity};
use sixm_net::handshake::{
    Accepted, HandshakeError, JoinError, Joined, ServerSettings, accept, join,
};
use sixm_net::{
    AdmissionPolicy, BuildId, CertificateVerifier, Closed, ConnectionLike, Listener, NetConfig,
    NetError, QuinnConnection, QuinnTransport, Rejection, ServerIdentity, SessionRegistry,
    Transport,
};
use sixm_proto::{Hello, PINNED_BITCODE_WIRE, PROTOCOL, Reject};
use sixm_telemetry::VirtualClock;
use tokio::time::timeout;

pub const LIMIT: Duration = Duration::from_secs(5);
pub const BUILD: BuildId = BuildId {
    timestamp: 1_794_606_036,
    hash: 0x7e4c_f638_cd8f_ebe3,
};
pub const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

pub struct AnyCertificate;

impl CertificateVerifier for AnyCertificate {
    fn verify(&self, _end_entity_der: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

/// Eight slots, and a ban on one name.
pub struct TestPolicy;

impl AdmissionPolicy for TestPolicy {
    fn mode(&self) -> AdmissionMode {
        AdmissionMode::Developer
    }

    fn capacity(&self) -> Option<usize> {
        Some(8)
    }

    fn admit(&self, identity: &VerifiedIdentity, players: usize) -> Result<(), Rejection> {
        if identity.name.as_deref() == Some("banned") {
            return Err(Rejection::Banned {
                reason: "griefing".to_owned(),
                expires_at: 0,
            });
        }
        if players >= 8 {
            return Err(Rejection::Capacity { limit: 8 });
        }
        Ok(())
    }
}

pub fn hello(name: &str) -> Hello {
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

pub fn registry(config: NetConfig) -> Mutex<SessionRegistry> {
    Mutex::new(SessionRegistry::new(
        config,
        Box::new(DevAuth::default()),
        Box::new(TestPolicy),
        Arc::new(VirtualClock::new(0, 0)),
    ))
}

pub struct Server {
    pub listener: Listener<QuinnConnection>,
    pub addr: SocketAddr,
    pub client: QuinnTransport,
    pub registry: Mutex<SessionRegistry>,
    pub settings: ServerSettings,
}

impl Server {
    pub async fn start(config: NetConfig) -> Self {
        let certificate = rcgen::generate_simple_self_signed(vec!["sixm".to_owned()])
            .expect("generate certificate");
        let identity = ServerIdentity::from_der(
            certificate.cert.der().to_vec(),
            certificate.signing_key.serialize_der(),
        );
        let listener = QuinnTransport::server(config.clone(), identity)
            .expect("server transport")
            .listen("127.0.0.1:0".parse().expect("loopback"))
            .await
            .expect("bind loopback");
        Self {
            addr: listener.local_addr().expect("address"),
            listener,
            client: QuinnTransport::client(config.clone(), Arc::new(AnyCertificate))
                .expect("client transport"),
            registry: registry(config),
            settings: ServerSettings {
                build: Some(BUILD),
                ..ServerSettings::default()
            },
        }
    }

    pub async fn connect(&self) -> Result<QuinnConnection, NetError> {
        self.client.connect(self.addr, sixm_proto::alpn()).await
    }

    /// Serves the next connection while `client` runs, and returns both outcomes.
    pub async fn serve<T>(
        &mut self,
        client: impl AsyncFnOnce(QuinnConnection) -> T,
    ) -> (Result<Accepted, HandshakeError>, T) {
        let connecting = self.client.connect(self.addr, sixm_proto::alpn());
        let (server, client) = timeout(LIMIT, async {
            tokio::join!(
                async {
                    let conn = self.listener.accept().await.expect("accept");
                    accept(&conn, &self.registry, &self.settings, || Tick(77)).await
                },
                async { client(connecting.await.expect("connect")).await }
            )
        })
        .await
        .expect("handshake bounded");
        (server, client)
    }

    pub async fn join(&mut self, hello: &Hello) -> Result<Joined, JoinError> {
        self.serve(async |conn| join(&conn, hello, LIMIT).await)
            .await
            .1
    }

    /// Joins, expects a refusal, and returns it with the close code and the time to the close.
    pub async fn refused(&mut self, hello: &Hello) -> (Reject, u64, Duration) {
        let (server, (joined, code, waited)) = self
            .serve(async |conn| {
                let joined = join(&conn, hello, LIMIT).await;
                let answered = Instant::now();
                (joined, close_code(&conn).await, answered.elapsed())
            })
            .await;
        let Err(JoinError::Rejected(reject)) = joined else {
            panic!("expected a refusal");
        };
        let Err(HandshakeError::Rejected(sent)) = server else {
            panic!("the server must report the refusal");
        };
        assert_eq!(sent, reject);
        (reject, code, waited)
    }

    pub fn sessions(&self) -> usize {
        self.registry.lock().expect("registry").len()
    }
}

pub async fn close_code(conn: &QuinnConnection) -> u64 {
    match conn.closed().await {
        Closed::ByPeer { code, .. } => code,
        other => panic!("expected a close from the server, got {other:?}"),
    }
}
