//! The handshake over loopback QUIC: every refusal, its close code, the limits and `Welcome`.

mod server;

use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use server::{BUILD, LIMIT, LOOPBACK, Server, close_code, hello, registry};
use sixm_common::Tick;
use sixm_net::handshake::{
    CLOSE_HANDSHAKE_TIMEOUT, CLOSE_RATE_LIMITED, HandshakeError, JoinError, ServerSettings, accept,
    join,
};
use sixm_net::{
    CONNECTIONS_PER_MINUTE_PER_IP, Closed, ConnectionLike, Datagram, NetConfig, NetError, Stream,
    Transport,
};
use sixm_proto::{Hello, ProtocolVersion};
use sixm_world::{EntityKind, World};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::timeout;

#[tokio::test]
async fn each_reject_code_arrives_with_the_matching_close_code() {
    let mut server = Server::start(NetConfig::default()).await;
    let cases = [
        (
            0x10,
            Hello {
                protocol: ProtocolVersion { major: 0, minor: 9 },
                ..hello("stale")
            },
        ),
        (
            0x12,
            Hello {
                game_build_hash: 1,
                ..hello("other-build")
            },
        ),
        (
            0x13,
            Hello {
                dev_name: None,
                ..hello("")
            },
        ),
        (0x14, hello("banned")),
    ];
    for (code, hello) in cases {
        let (reject, close, waited) = server.refused(&hello).await;
        assert_eq!(u64::from(reject.code), code);
        assert_eq!(close, code);
        // The server closes on the acknowledgement; its fallback would take a second.
        assert!(
            waited < Duration::from_millis(900),
            "closed after {waited:?}"
        );
        assert_eq!(server.sessions(), 0);
    }
}

#[tokio::test]
async fn the_ninth_client_is_refused_and_the_world_does_not_change() {
    let mut server = Server::start(NetConfig::default()).await;
    let mut world = World::new();
    let mut joined = Vec::new();
    for index in 1..=8u32 {
        let welcome = server
            .join(&hello(&format!("bot-{index}")))
            .await
            .expect("one of the first eight")
            .welcome;
        assert_eq!(welcome.session, index);
        world
            .spawn(EntityKind::Ped, 0, [0.0; 3], 0.0, 0)
            .expect("room for a ped");
        joined.push(welcome);
    }

    let (reject, close, _) = server.refused(&hello("bot-9")).await;
    assert_eq!((reject.code, close, reject.limit), (0x11, 0x11, 8));
    assert_eq!(server.sessions(), 8);
    assert_eq!(world.live_count(), 8);

    // A stale client still learns that it is stale, not that the server is full.
    let stale = Hello {
        bitcode: 0x0009,
        ..hello("stale")
    };
    assert_eq!(server.refused(&stale).await.0.code, 0x10);
}

#[tokio::test]
async fn welcome_carries_the_server_values() {
    let mut server = Server::start(NetConfig::default()).await;
    server.settings = ServerSettings {
        build: Some(BUILD),
        tick_hz: 15,
        snapshot_hz: 10,
        n_ped: 32,
        n_vehicle: 9,
        interp_delay_ms: 250,
        routing_bucket: 3,
    };
    let hello = hello("bot-1");
    let (accepted, (joined, cap)) = server
        .serve(async |conn| {
            let cap = conn.max_datagram_payload();
            (join(&conn, &hello, LIMIT).await, cap)
        })
        .await;
    let accepted = accepted.expect("admitted");
    let welcome = joined.expect("joined").welcome;
    assert_eq!(welcome.session, accepted.admission.session.id.0);
    assert_eq!(welcome.server_tick, 77);
    assert_eq!((welcome.tick_hz, welcome.snapshot_hz), (15, 10));
    assert_eq!((welcome.n_ped, welcome.n_vehicle), (32, 9));
    assert_eq!(welcome.interp_delay_ms, 250);
    assert_eq!(usize::from(welcome.datagram_cap), cap);
    assert_eq!(welcome.routing_bucket, 3);

    let registry = server.registry.lock().expect("registry");
    let session = registry
        .session(accepted.admission.session.id)
        .expect("active session");
    assert_eq!(session.last_seen_tick, Tick(77));
    assert_eq!(*session, accepted.admission.session);
}

/// Writes one raw frame instead of a well-formed `Hello`, and returns the close code.
async fn send_frame(server: &mut Server, frame: &[u8]) -> (HandshakeError, u64) {
    let (outcome, code) = server
        .serve(async |conn| {
            let mut stream = conn.open_stream().await.expect("open stream");
            stream.write_frame(frame).await.expect("write frame");
            close_code(&conn).await
        })
        .await;
    (outcome.err().expect("refused"), code)
}

#[tokio::test]
async fn a_hello_that_breaks_the_layout_is_refused_as_protocol() {
    let mut server = Server::start(NetConfig::default()).await;
    let mut trailing = hello("bot-1").encode().expect("encode");
    trailing.push(0);
    let mut alien = trailing.clone();
    alien[0] ^= 0xFF;
    for (frame, reason) in [
        (trailing, "trailing bytes"),
        (alien, "magic"),
        (vec![0; 513], "over the 512-byte cap"),
        (Vec::new(), "truncated"),
    ] {
        let (error, code) = send_frame(&mut server, &frame).await;
        assert_eq!(code, 0x10, "{reason}");
        assert!(error.to_string().contains(reason), "{error}");
        assert_eq!(server.sessions(), 0);
    }
}

#[tokio::test]
async fn a_silent_peer_keeps_its_stub_until_the_timeout_and_is_then_closed() {
    let config = NetConfig {
        handshake_timeout: Duration::from_millis(1_000),
        max_half_open_per_ip: 1,
        ..NetConfig::default()
    };
    let mut server = Server::start(config).await;
    let silent = server.connect().await.expect("connect");
    let conn = server.listener.accept().await.expect("accept");
    let stalled = accept(&conn, &server.registry, &server.settings, || Tick(0));
    let (outcome, second, code) = timeout(LIMIT, async {
        tokio::join!(
            stalled,
            async { server.client.connect(server.addr, sixm_proto::alpn()).await },
            close_code(&silent)
        )
    })
    .await
    .expect("closed at the handshake timeout");
    assert!(matches!(outcome, Err(HandshakeError::Timeout)));
    assert_eq!(code, u64::from(CLOSE_HANDSHAKE_TIMEOUT));
    assert!(second.is_err(), "the silent peer held the only stub");
    assert_eq!(server.sessions(), 0);

    let permits = {
        let mut registry = server.registry.lock().expect("registry");
        (0..20)
            .filter(|_| registry.check_join_rate(LOOPBACK).is_ok())
            .count()
    };
    assert_eq!(
        permits as u32,
        CONNECTIONS_PER_MINUTE_PER_IP - 1,
        "the silent peer was charged one connection"
    );
    server.connect().await.expect("the stub is free again");
}

#[tokio::test]
async fn an_address_over_its_rate_is_closed_before_any_read() {
    let mut server = Server::start(NetConfig::default()).await;
    {
        let mut registry = server.registry.lock().expect("registry");
        while registry.check_join_rate(LOOPBACK).is_ok() {}
    }
    let hello = hello("bot-1");
    let (outcome, joined) = server
        .serve(async |conn| join(&conn, &hello, LIMIT).await)
        .await;
    assert!(matches!(outcome, Err(HandshakeError::RateLimited { .. })));
    let Err(JoinError::Closed { code, .. }) = joined else {
        panic!("expected a close without an answer");
    };
    assert_eq!(code, u64::from(CLOSE_RATE_LIMITED));
}

/// A connection whose only stream yields a few bytes, then nothing.
#[derive(Clone, Default)]
struct StallingPeer(Arc<Mutex<Option<u32>>>);

struct Partial(bool);

impl AsyncRead for Partial {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if std::mem::replace(&mut self.0, true) {
            return Poll::Pending;
        }
        // Half a length prefix.
        out.put_slice(&[0, 0]);
        Poll::Ready(Ok(()))
    }
}

/// Swallows everything; the peer never gets an answer anyway.
impl AsyncWrite for Partial {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Poll::Ready(Ok(bytes.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl ConnectionLike for StallingPeer {
    fn max_datagram_payload(&self) -> usize {
        0
    }

    fn send_datagram(&self, _: &[u8]) -> Result<(), NetError> {
        Ok(())
    }

    async fn recv_datagram(&self) -> Result<Datagram, NetError> {
        std::future::pending().await
    }

    async fn open_stream(&self) -> Result<Stream, NetError> {
        std::future::pending().await
    }

    async fn accept_stream(&self) -> Result<Stream, NetError> {
        Ok(Stream::new(
            Box::new(Partial(false)),
            Box::new(Partial(false)),
        ))
    }

    fn remote_address(&self) -> SocketAddr {
        SocketAddr::from((LOOPBACK, 1))
    }

    fn rtt(&self) -> Duration {
        Duration::ZERO
    }

    fn close_with(&self, code: u32, _: &str) {
        *self.0.lock().expect("code") = Some(code);
    }

    async fn closed(&self) -> Closed {
        std::future::pending().await
    }
}

#[tokio::test]
async fn a_peer_that_stalls_inside_its_hello_is_closed_at_the_timeout() {
    let limit = Duration::from_millis(200);
    let registry = registry(NetConfig {
        handshake_timeout: limit,
        ..NetConfig::default()
    });
    let peer = StallingPeer::default();
    let started = Instant::now();
    let outcome = timeout(
        LIMIT,
        accept(&peer, &registry, &ServerSettings::default(), || Tick(0)),
    )
    .await
    .expect("bounded");
    assert!(matches!(outcome, Err(HandshakeError::Timeout)));
    assert!(started.elapsed() >= limit);
    assert_eq!(*peer.0.lock().expect("code"), Some(CLOSE_HANDSHAKE_TIMEOUT));
}
