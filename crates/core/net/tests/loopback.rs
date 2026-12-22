//! Loopback QUIC, ALPN refusal, half-open limits and allocation checks.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use sixm_net::{
    CertificateVerifier, ConnectionLike, Datagram, Listener, NetConfig, NetError, QuinnConnection,
    QuinnTransport, ServerIdentity, Transport,
};
use sixm_proto::limits::{MAX_DATAGRAM_PAYLOAD, TARGET_DATAGRAM_PAYLOAD};
use tokio::sync::mpsc;
use tokio::time::timeout;

const LOOPBACK_EXCHANGE: Duration = Duration::from_secs(60);
const SEND_INTERVAL: Duration = Duration::from_millis(33);

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

struct CountingAllocator;

// SAFETY: every method forwards to the system allocator with the same layout
// and pointer arguments.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.with(Cell::get) {
            ALLOCATIONS.with(|count| count.set(count.get() + 1));
        }
        // SAFETY: forwarded unchanged from this allocator method.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: forwarded unchanged from this allocator method.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn count_allocations<T>(f: impl FnOnce() -> T) -> (T, usize) {
    ALLOCATIONS.with(|_| {});
    COUNTING.with(|_| {});
    ALLOCATIONS.with(|count| count.set(0));
    COUNTING.with(|counting| counting.set(true));
    let result = f();
    COUNTING.with(|counting| counting.set(false));
    let allocations = ALLOCATIONS.with(Cell::get);
    (result, allocations)
}

struct TrustedCertificate(Vec<u8>);

impl CertificateVerifier for TrustedCertificate {
    fn verify(&self, end_entity_der: &[u8]) -> Result<(), String> {
        if end_entity_der == self.0 {
            Ok(())
        } else {
            Err("unexpected certificate".to_owned())
        }
    }
}

fn test_identity() -> (ServerIdentity, Vec<u8>) {
    let certificate =
        rcgen::generate_simple_self_signed(vec!["sixm".to_owned()]).expect("generate certificate");
    let cert_der = certificate.cert.der().to_vec();
    let key_der = certificate.signing_key.serialize_der();
    (
        ServerIdentity::from_der(cert_der.clone(), key_der),
        cert_der,
    )
}

fn loopback_addr() -> SocketAddr {
    "127.0.0.1:0".parse().expect("loopback address")
}

async fn listen(config: NetConfig) -> (Listener<QuinnConnection>, SocketAddr, QuinnTransport) {
    let (identity, cert_der) = test_identity();
    let server = QuinnTransport::server(config.clone(), identity).expect("server transport");
    let listener = server
        .listen(loopback_addr())
        .await
        .expect("bind loopback listener");
    let addr = listener.local_addr().expect("listener address");
    let client = QuinnTransport::client(config, Arc::new(TrustedCertificate(cert_der)))
        .expect("client transport");
    (listener, addr, client)
}

/// A UDP proxy between a QUIC client and the server that forwards the Retry
/// and the server's handshake flight, then drops the client's Finished packet.
/// The client completes its local handshake, while the server stays in a
/// half-open handshake until its handshake timeout closes it.
struct StallingProxy {
    addr: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for StallingProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn spawn_stalling_proxy(server_addr: SocketAddr) -> StallingProxy {
    let front = tokio::net::UdpSocket::bind(loopback_addr())
        .await
        .expect("proxy front");
    let back = tokio::net::UdpSocket::bind(loopback_addr())
        .await
        .expect("proxy back");
    let front_addr = front.local_addr().expect("proxy front address");
    back.connect(server_addr)
        .await
        .expect("connect proxy back to server");
    let task = tokio::spawn(async move {
        let mut from_client = vec![0u8; 65536];
        let mut from_server = vec![0u8; 65536];
        let mut client: Option<SocketAddr> = None;
        let mut saw_server = false;
        let mut client_after_retry = 0usize;
        loop {
            tokio::select! {
                result = front.recv_from(&mut from_client) => {
                    let (len, src) = result.expect("proxy front recv");
                    client = Some(src);
                    let forward = if !saw_server {
                        true
                    } else if client_after_retry == 0 {
                        client_after_retry += 1;
                        true
                    } else {
                        false
                    };
                    if forward {
                        back.send(&from_client[..len])
                            .await
                            .expect("proxy forward to server");
                    }
                }
                result = back.recv(&mut from_server) => {
                    let len = result.expect("proxy back recv");
                    saw_server = true;
                    if let Some(dst) = client {
                        front
                            .send_to(&from_server[..len], dst)
                            .await
                            .expect("proxy forward to client");
                    }
                }
            }
        }
    });
    StallingProxy {
        addr: front_addr,
        task,
    }
}

async fn stalled_client(
    proxy: &StallingProxy,
    client_transport: &QuinnTransport,
) -> QuinnConnection {
    timeout(
        Duration::from_secs(5),
        client_transport.connect(proxy.addr, sixm_proto::alpn()),
    )
    .await
    .expect("stalled connect bounded")
    .expect("client completes its local handshake through the proxy")
}

#[tokio::test]
async fn loopback_exchanges_sixty_seconds_of_datagrams_at_target_payload() {
    let (mut listener, addr, client_transport) = listen(NetConfig::default()).await;
    let accept = tokio::spawn(async move { listener.accept().await.expect("server accept") });
    let client = client_transport
        .connect(addr, sixm_proto::alpn())
        .await
        .expect("client connect");
    let server = accept.await.expect("accept task");

    assert!(client.max_datagram_payload() >= TARGET_DATAGRAM_PAYLOAD);
    assert!(server.max_datagram_payload() >= TARGET_DATAGRAM_PAYLOAD);

    let payload = Arc::new(vec![0x3Cu8; TARGET_DATAGRAM_PAYLOAD]);
    let deadline = tokio::time::Instant::now() + LOOPBACK_EXCHANGE;
    let client_receiver = client.clone();
    let server_receiver = server.clone();
    let client_sender = client;
    let server_sender = server;

    async fn receive(conn: QuinnConnection, deadline: tokio::time::Instant) -> usize {
        let mut received = 0usize;
        loop {
            let result = tokio::select! {
                biased;
                result = conn.recv_datagram() => result,
                () = tokio::time::sleep_until(deadline) => break,
            };
            let datagram: Datagram = result.expect("datagram received without error");
            assert_eq!(datagram.len(), TARGET_DATAGRAM_PAYLOAD);
            received += 1;
        }
        received
    }

    async fn send(
        conn: QuinnConnection,
        payload: Arc<Vec<u8>>,
        deadline: tokio::time::Instant,
    ) -> usize {
        let mut sent = 0usize;
        while tokio::time::Instant::now() < deadline {
            conn.send_datagram(&payload).expect("datagram send");
            sent += 1;
            tokio::time::sleep(SEND_INTERVAL).await;
        }
        sent
    }

    let receive_deadline = deadline + Duration::from_millis(200);
    let (client_received, server_received, client_sent, server_sent) = tokio::join!(
        receive(client_receiver, receive_deadline),
        receive(server_receiver, receive_deadline),
        send(client_sender, Arc::clone(&payload), deadline),
        send(server_sender, payload, deadline),
    );

    println!(
        "datagrams client sent {client_sent} received {client_received}; \
         server sent {server_sent} received {server_received}"
    );
    assert!(client_sent >= 1_000, "client sent only {client_sent}");
    assert!(server_sent >= 1_000, "server sent only {server_sent}");
    assert!(
        client_received + 8 >= server_sent,
        "client received {client_received} of {server_sent}"
    );
    assert!(
        server_received + 8 >= client_sent,
        "server received {server_received} of {client_sent}"
    );
}

#[tokio::test]
async fn peer_with_a_different_alpn_is_refused_at_the_tls_layer() {
    let (mut listener, addr, client_transport) = listen(NetConfig::default()).await;
    let server = tokio::spawn(async move { listener.accept().await });

    let result = timeout(
        Duration::from_secs(5),
        client_transport.connect(addr, b"sixm/9.9"),
    )
    .await
    .expect("connect future bounded");
    let error = result.expect_err("wrong ALPN must fail the handshake");
    match error {
        NetError::Transport(message) => {
            assert!(
                message.to_lowercase().contains("protocol"),
                "expected a TLS ALPN error, got {message}"
            );
        }
        other => panic!("expected a transport error, got {other:?}"),
    }
    server.abort();
}

#[tokio::test]
async fn loopback_stream_exchanges_zero_length_and_multi_byte_frames() {
    let (mut listener, addr, client_transport) = listen(NetConfig::default()).await;
    let accept = tokio::spawn(async move { listener.accept().await.expect("server accept") });
    let client = client_transport
        .connect(addr, sixm_proto::alpn())
        .await
        .expect("client connect");
    let server = accept.await.expect("accept task");

    let payload: Vec<u8> = (0..1024).map(|index| (index % 251) as u8).collect();
    let reply = vec![0x5Au8; 1300];

    let client_open = async {
        let mut stream = client.open_stream().await.expect("client open stream");
        stream
            .write_frame(&[])
            .await
            .expect("client write empty frame");
        stream
            .write_frame(&payload)
            .await
            .expect("client write payload frame");
        stream
    };
    let (server_stream, client_stream) = tokio::join!(server.accept_stream(), client_open);
    let mut client_stream = client_stream;
    let mut server_stream = server_stream.expect("server accept stream");

    let mut out = vec![0u8; 2048];
    let len = server_stream
        .read_frame(&mut out)
        .await
        .expect("server read empty frame");
    assert_eq!(len, 0);
    let len = server_stream
        .read_frame(&mut out)
        .await
        .expect("server read payload frame");
    assert_eq!(&out[..len], payload.as_slice());

    let ((), ()) = tokio::join!(
        async {
            server_stream
                .write_frame(&[])
                .await
                .expect("server write empty frame");
            server_stream
                .write_frame(&reply)
                .await
                .expect("server write reply frame");
        },
        async {
            let mut out = vec![0u8; 2048];
            let len = client_stream
                .read_frame(&mut out)
                .await
                .expect("client read empty frame");
            assert_eq!(len, 0);
            let len = client_stream
                .read_frame(&mut out)
                .await
                .expect("client read reply frame");
            assert_eq!(&out[..len], reply.as_slice());
        }
    );
}

#[tokio::test]
async fn stalled_handshake_does_not_block_another_peer() {
    let config = NetConfig {
        handshake_timeout: Duration::from_secs(5),
        ..NetConfig::default()
    };
    let (mut listener, addr, client_transport) = listen(config).await;
    let (accepted_tx, mut accepted_rx) = mpsc::unbounded_channel();
    let server_task = tokio::spawn(async move {
        while let Ok(conn) = listener.accept().await {
            if accepted_tx.send(conn).is_err() {
                break;
            }
        }
    });

    let proxy = spawn_stalling_proxy(addr).await;
    let stalled = stalled_client(&proxy, &client_transport).await;

    // A second peer completes its handshake and is accepted while the stalled
    // peer holds its half-open stub.
    let direct = timeout(
        Duration::from_secs(2),
        client_transport.connect(addr, sixm_proto::alpn()),
    )
    .await
    .expect("direct connect bounded")
    .expect("direct peer accepted while another handshake is stalled");
    let accepted = timeout(Duration::from_secs(2), accepted_rx.recv())
        .await
        .expect("direct accept bounded")
        .expect("accepted direct connection");

    drop(accepted);
    drop(direct);
    drop(stalled);
    drop(proxy);
    server_task.abort();
}

#[tokio::test]
async fn half_open_cap_refuses_the_ninth_peer_and_timeout_frees_its_stub() {
    let config = NetConfig {
        handshake_timeout: Duration::from_secs(2),
        ..NetConfig::default()
    };
    let (mut listener, addr, client_transport) = listen(config).await;
    let (accepted_tx, mut accepted_rx) = mpsc::unbounded_channel();
    let server_task = tokio::spawn(async move {
        while let Ok(conn) = listener.accept().await {
            if accepted_tx.send(conn).is_err() {
                break;
            }
        }
    });

    let mut proxies = Vec::new();
    let mut stalled = Vec::new();
    for _ in 0..8 {
        let proxy = spawn_stalling_proxy(addr).await;
        let connection = stalled_client(&proxy, &client_transport).await;
        proxies.push(proxy);
        stalled.push(connection);
    }

    // Ninth peer from the same address is refused at accept time, before any
    // session can be allocated, while the eight stalled handshakes hold stubs.
    let ninth = timeout(
        Duration::from_secs(5),
        client_transport.connect(addr, sixm_proto::alpn()),
    )
    .await
    .expect("refusal bounded");
    assert!(
        matches!(ninth, Err(NetError::Transport(_))),
        "ninth connection must be refused, got {ninth:?}"
    );
    assert!(
        accepted_rx.try_recv().is_err(),
        "refused peer must not produce a connection"
    );

    // At the handshake timeout the server closes the un-promoted handshakes;
    // the peers observe the close well before the 30 s idle timeout.
    timeout(Duration::from_secs(3), async {
        for connection in &stalled {
            let result = connection.recv_datagram().await;
            assert!(
                result.is_err(),
                "stalled connection must be closed at the handshake timeout"
            );
        }
    })
    .await
    .expect("stalled connections closed at the handshake timeout");

    // Once the timed-out stubs are gone, a new peer is accepted again.
    let later = timeout(
        Duration::from_secs(5),
        client_transport.connect(addr, sixm_proto::alpn()),
    )
    .await
    .expect("post-timeout connect bounded")
    .expect("stub freed after handshake timeout");
    let later_server = timeout(Duration::from_secs(5), accepted_rx.recv())
        .await
        .expect("post-timeout accept bounded")
        .expect("server connection after timeout");

    drop(later);
    drop(later_server);
    drop(stalled);
    drop(proxies);
    server_task.abort();
}

#[test]
fn datagram_receive_buffer_path_allocates_nothing() {
    let source = vec![0xA7u8; MAX_DATAGRAM_PAYLOAD];
    let (result, allocations) = count_allocations(|| {
        let mut last_len = 0;
        for _ in 0..64 {
            let datagram =
                Datagram::from_slice(&source, MAX_DATAGRAM_PAYLOAD).expect("fits the cap");
            last_len = datagram.len();
            assert!(datagram.as_slice().iter().all(|&byte| byte == 0xA7));
        }
        last_len
    });
    assert_eq!(result, MAX_DATAGRAM_PAYLOAD);
    assert_eq!(allocations, 0, "datagram receive path must not allocate");
}

/// A game that loads, or a machine that is busy, does not read for a moment. What the server sent
/// in it is still there after.
#[tokio::test]
async fn a_pause_of_the_receiver_loses_nothing() {
    let (mut listener, addr, client) = listen(NetConfig::default()).await;
    let (server, client) = tokio::join!(
        async { listener.accept().await.expect("a client") },
        async { client.connect(addr, sixm_proto::alpn()).await.expect("up") },
    );
    // One second of snapshots, in two datagrams each, and of echoes.
    let payload = client.max_datagram_payload();
    for number in 0..70 {
        server.send_datagram(&vec![number; payload]).expect("sent");
        // Slower than a burst, which the link itself may cut.
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let received = async {
        let mut numbers = Vec::new();
        for _ in 0..70 {
            numbers.push(client.recv_datagram().await.expect("up").as_slice()[0]);
        }
        numbers
    };
    let numbers = timeout(Duration::from_secs(1), received).await;
    assert_eq!(numbers, Ok((0..70).collect()));
}
