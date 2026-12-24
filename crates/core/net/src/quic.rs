//! The QUIC implementation of the transport seam, through `quinn`.
//!
//! This is the only module in the workspace that names `quinn` types
//! (networking.md §1). Everything it returns to the rest of the crate is a
//! `sixm-net` type from `transport.rs`, `datagram.rs` or `stream.rs`.

use std::error::Error as StdError;
use std::fmt;
use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};

use bytes::Bytes;
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use quinn::rustls;
use quinn::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use quinn::rustls::pki_types::{
    CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime,
};
use quinn::rustls::{DigitallySignedStruct, Error as RustlsError, SignatureScheme};
use socket2::{Domain, Protocol, SockRef, Socket, Type};
use tokio::io::AsyncWrite;
use tokio::sync::{mpsc, oneshot};
use tokio::task::{JoinHandle, JoinSet};

use crate::config::{MAX_CONCURRENT_BIDI_STREAMS, MAX_FILE_STREAMS, NetConfig};
use crate::datagram::{self, Datagram};
use crate::error::{NetError, Result};
use crate::record::{ConnectionRecorder, RecordHandle, RecordKind};
use crate::stream::Stream;
use crate::transport::{Closed, ConnectionLike, HalfOpen, Listener, ListenerBackend, Transport};

/// Trust decision hook for the server's end-entity certificate.
///
/// [`PinnedServer`](crate::PinnedServer) is the one a client uses.
pub trait CertificateVerifier: Send + Sync + 'static {
    /// Returns `Ok(())` when the DER-encoded end-entity certificate is trusted.
    fn verify(&self, end_entity_der: &[u8]) -> std::result::Result<(), String>;
}

/// The server's TLS certificate chain and private key, in DER form.
#[derive(Clone, Debug)]
pub struct ServerIdentity {
    /// DER-encoded certificate chain, leaf first.
    pub cert_chain: Vec<Vec<u8>>,
    /// PKCS#8 DER-encoded private key.
    pub private_key: Vec<u8>,
}

impl ServerIdentity {
    /// Builds an identity from a chain and a PKCS#8 DER private key.
    pub fn new(cert_chain: Vec<Vec<u8>>, private_key: Vec<u8>) -> Self {
        Self {
            cert_chain,
            private_key,
        }
    }

    /// Builds an identity from one self-signed certificate and its key.
    pub fn from_der(cert_der: Vec<u8>, private_key: Vec<u8>) -> Self {
        Self {
            cert_chain: vec![cert_der],
            private_key,
        }
    }
}

/// A `sixm-net` transport backed by one `quinn` endpoint per listen or connect.
pub struct QuinnTransport {
    config: NetConfig,
    server_config: Option<quinn::ServerConfig>,
    verifier: Option<Arc<dyn CertificateVerifier>>,
    recorder: Option<RecordHandle>,
}

impl QuinnTransport {
    /// Builds a server transport that authenticates with `identity`.
    pub fn server(config: NetConfig, identity: ServerIdentity) -> Result<Self> {
        let server_config = build_server_config(&config, &identity)?;
        Ok(Self {
            config,
            server_config: Some(server_config),
            verifier: None,
            recorder: None,
        })
    }

    /// Builds a client transport that delegates certificate trust to `verifier`.
    pub fn client(config: NetConfig, verifier: Arc<dyn CertificateVerifier>) -> Result<Self> {
        Ok(Self {
            config,
            server_config: None,
            verifier: Some(verifier),
            recorder: None,
        })
    }

    /// Records everything that crosses the connections made from now on (observability.md §7).
    pub fn with_recorder(mut self, recorder: RecordHandle) -> Self {
        self.recorder = Some(recorder);
        self
    }
}

impl Transport for QuinnTransport {
    type Conn = QuinnConnection;

    fn listen(
        &self,
        addr: SocketAddr,
    ) -> impl Future<Output = Result<Listener<Self::Conn>>> + Send {
        let server_config = self.server_config.clone();
        let config = self.config.clone();
        let recorder = self.recorder.clone();
        async move {
            let server_config = server_config.ok_or_else(|| {
                NetError::Config("transport was built without a server identity".to_owned())
            })?;
            let socket = bind_udp_socket(addr)?;
            enlarge_buffers(&socket);
            let runtime = quinn::default_runtime().ok_or_else(|| {
                NetError::Config("no tokio runtime available for quinn".to_owned())
            })?;
            let endpoint =
                quinn::Endpoint::new(endpoint_config(), Some(server_config), socket, runtime)?;
            let gate = Arc::new(Mutex::new(HalfOpenGate::new(
                config.max_half_open(),
                config.max_half_open_per_ip,
                config.handshake_timeout,
            )));
            let (sender, receiver) = mpsc::channel(config.max_half_open());
            let accept_task = tokio::spawn(run_accept_loop(
                endpoint.clone(),
                Arc::clone(&gate),
                config.handshake_timeout,
                config.max_datagram_payload,
                sender,
            ));
            let backend = QuicListener {
                endpoint,
                receiver,
                accept_task,
                recorder,
            };
            Ok(Listener::new(Box::new(backend)))
        }
    }

    fn connect(
        &self,
        addr: SocketAddr,
        alpn: &[u8],
    ) -> impl Future<Output = Result<Self::Conn>> + Send {
        let config = self.config.clone();
        let recorder = self.recorder.clone();
        let verifier = self.verifier.clone();
        let alpn = alpn.to_vec();
        async move {
            let verifier = verifier.ok_or_else(|| {
                NetError::Config("transport was built without a certificate verifier".to_owned())
            })?;
            if alpn.is_empty() {
                return Err(NetError::Config("ALPN must not be empty".to_owned()));
            }
            let client_config = build_client_config(&config, &alpn, verifier)?;
            let socket = bind_udp_socket(client_bind_address(addr))?;
            let runtime = quinn::default_runtime().ok_or_else(|| {
                NetError::Config("no tokio runtime available for quinn".to_owned())
            })?;
            let endpoint = quinn::Endpoint::new(endpoint_config(), None, socket, runtime)?;
            let connecting = endpoint
                .connect_with(client_config, addr, "sixm")
                .map_err(|error| transport_error("connect", error))?;
            let conn = connecting
                .await
                .map_err(|error| transport_error("handshake", error))?;
            Ok(
                QuinnConnection::new(conn, endpoint, config.max_datagram_payload)
                    .with_recorder(recorder.as_ref()),
            )
        }
    }
}

/// One established QUIC connection.
#[derive(Clone)]
pub struct QuinnConnection {
    conn: quinn::Connection,
    endpoint: quinn::Endpoint,
    configured_max_datagram_payload: usize,
    /// Present on accepted connections until the handshake takes it.
    half_open: Arc<Mutex<Option<HalfOpen>>>,
    recorder: Option<ConnectionRecorder>,
}

impl QuinnConnection {
    fn new(
        conn: quinn::Connection,
        endpoint: quinn::Endpoint,
        configured_max_datagram_payload: usize,
    ) -> Self {
        Self {
            conn,
            endpoint,
            configured_max_datagram_payload,
            half_open: Arc::default(),
            recorder: None,
        }
    }

    fn with_half_open(self, half_open: HalfOpen) -> Self {
        Self {
            half_open: Arc::new(Mutex::new(Some(half_open))),
            ..self
        }
    }

    fn with_recorder(self, recorder: Option<&RecordHandle>) -> Self {
        Self {
            recorder: recorder.map(RecordHandle::connection),
            ..self
        }
    }

    /// The peer's socket address.
    pub fn peer_addr(&self) -> SocketAddr {
        self.conn.remote_address()
    }

    /// Gracefully closes the connection with application code 0.
    pub fn close(&self) {
        self.conn.close(0u32.into(), b"done");
    }

    /// Waits until the endpoint has flushed pending sends, including `CONNECTION_CLOSE`.
    pub async fn wait_idle(&self) {
        self.endpoint.wait_idle().await;
    }
}

impl ConnectionLike for QuinnConnection {
    fn max_datagram_payload(&self) -> usize {
        datagram::clamp_datagram_payload(
            self.configured_max_datagram_payload,
            self.conn.max_datagram_size(),
        )
    }

    fn send_datagram(&self, payload: &[u8]) -> Result<()> {
        self.send_datagram_bytes(Bytes::copy_from_slice(payload))
    }

    fn send_datagram_bytes(&self, payload: Bytes) -> Result<()> {
        let conn = &self.conn;
        datagram::send_datagram_checked(
            self.configured_max_datagram_payload,
            conn.max_datagram_size(),
            &payload,
            |_| {
                conn.send_datagram(payload.clone())
                    .map_err(|error| transport_error("send datagram", error))
            },
        )?;
        if let Some(recorder) = &self.recorder {
            recorder.record(RecordKind::DatagramOut, &payload);
        }
        Ok(())
    }

    fn recv_datagram(&self) -> impl Future<Output = Result<Datagram>> + Send {
        let conn = self.conn.clone();
        let cap = self
            .configured_max_datagram_payload
            .min(sixm_proto::MAX_DATAGRAM_PAYLOAD);
        let recorder = self.recorder.clone();
        async move {
            let bytes = conn
                .read_datagram()
                .await
                .map_err(|error| transport_error("receive datagram", error))?;
            let datagram = Datagram::from_slice(&bytes, cap)?;
            if let Some(recorder) = &recorder {
                recorder.record(RecordKind::DatagramIn, datagram.as_slice());
            }
            Ok(datagram)
        }
    }

    fn open_stream(&self) -> impl Future<Output = Result<Stream>> + Send {
        let conn = self.conn.clone();
        let recorder = self.recorder.clone();
        async move {
            let (send, recv) = conn
                .open_bi()
                .await
                .map_err(|error| transport_error("open stream", error))?;
            Ok(Stream::new(Box::new(recv), Box::new(AckedSend::new(send))).recorded(recorder))
        }
    }

    fn accept_stream(&self) -> impl Future<Output = Result<Stream>> + Send {
        let conn = self.conn.clone();
        let recorder = self.recorder.clone();
        async move {
            let (send, recv) = conn
                .accept_bi()
                .await
                .map_err(|error| transport_error("accept stream", error))?;
            Ok(Stream::new(Box::new(recv), Box::new(AckedSend::new(send))).recorded(recorder))
        }
    }

    fn remote_address(&self) -> SocketAddr {
        self.conn.remote_address()
    }

    fn rtt(&self) -> Duration {
        self.conn.rtt()
    }

    fn close_with(&self, code: u32, reason: &str) {
        self.conn.close(code.into(), reason.as_bytes());
    }

    fn closed(&self) -> impl Future<Output = Closed> + Send {
        let conn = self.conn.clone();
        async move {
            match conn.closed().await {
                quinn::ConnectionError::ApplicationClosed(close) => Closed::ByPeer {
                    code: close.error_code.into_inner(),
                    reason: String::from_utf8_lossy(&close.reason).into_owned(),
                },
                quinn::ConnectionError::LocallyClosed => Closed::Locally,
                error => Closed::Lost(error.to_string()),
            }
        }
    }

    fn take_half_open(&self) -> Option<HalfOpen> {
        self.half_open
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }
}

/// A send stream whose shutdown waits for the peer to acknowledge every byte.
///
/// `quinn` drops unsent data when the connection closes, so a last message is only safe to follow
/// with a close once it is acknowledged.
struct AckedSend {
    send: quinn::SendStream,
    acknowledged: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
}

impl AckedSend {
    fn new(send: quinn::SendStream) -> Self {
        Self {
            send,
            acknowledged: None,
        }
    }
}

impl AsyncWrite for AckedSend {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        AsyncWrite::poll_write(Pin::new(&mut self.send), cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        AsyncWrite::poll_flush(Pin::new(&mut self.send), cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.acknowledged.is_none() {
            ready!(AsyncWrite::poll_shutdown(Pin::new(&mut self.send), cx))?;
            let stopped = self.send.stopped();
            self.acknowledged = Some(Box::pin(async move {
                // An error means the connection is gone: there is nobody left to wait for.
                let _ = stopped.await;
            }));
        }
        match &mut self.acknowledged {
            Some(acknowledged) => acknowledged.as_mut().poll(cx).map(Ok),
            None => Poll::Ready(Ok(())),
        }
    }
}

impl fmt::Debug for QuinnConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QuinnConnection")
            .field("peer", &self.conn.remote_address())
            .field("max_datagram_payload", &self.max_datagram_payload())
            .finish_non_exhaustive()
    }
}

struct QuicListener {
    endpoint: quinn::Endpoint,
    receiver: mpsc::Receiver<QuinnConnection>,
    accept_task: JoinHandle<()>,
    recorder: Option<RecordHandle>,
}

impl Drop for QuicListener {
    fn drop(&mut self) {
        self.accept_task.abort();
    }
}

impl ListenerBackend<QuinnConnection> for QuicListener {
    fn accept(&mut self) -> Pin<Box<dyn Future<Output = Result<QuinnConnection>> + Send + '_>> {
        Box::pin(self.accept_inner())
    }

    fn local_addr(&self) -> Result<SocketAddr> {
        self.endpoint.local_addr().map_err(NetError::Io)
    }
}

impl QuicListener {
    async fn accept_inner(&mut self) -> Result<QuinnConnection> {
        let connection = self
            .receiver
            .recv()
            .await
            .ok_or_else(|| NetError::Transport("listener closed".to_owned()))?;
        Ok(connection.with_recorder(self.recorder.as_ref()))
    }
}

async fn run_accept_loop(
    endpoint: quinn::Endpoint,
    gate: Arc<Mutex<HalfOpenGate>>,
    handshake_timeout: Duration,
    max_datagram_payload: usize,
    sender: mpsc::Sender<QuinnConnection>,
) {
    let mut handshakes = JoinSet::new();
    loop {
        tokio::select! {
            incoming = endpoint.accept() => {
                let Some(incoming) = incoming else {
                    break;
                };
                let ip = incoming.remote_address().ip();
                if !incoming.remote_address_validated() {
                    // Address validation (Retry) is enabled: answer an unvalidated
                    // Initial with Retry and allocate no stub or session for it.
                    if incoming.may_retry() {
                        let _ = incoming.retry();
                    } else {
                        incoming.refuse();
                    }
                    continue;
                }
                let guard = match HalfOpenGate::try_acquire(&gate, ip, Instant::now()) {
                    Ok(guard) => guard,
                    Err(error) => {
                        incoming.refuse();
                        tracing::debug!(peer = %ip, %error, "refusing connection at accept time");
                        continue;
                    }
                };
                let connecting = match incoming.accept() {
                    Ok(connecting) => connecting,
                    Err(error) => {
                        drop(guard);
                        tracing::debug!(peer = %ip, %error, "accepting connection failed");
                        continue;
                    }
                };
                let connection_endpoint = endpoint.clone();
                let sender = sender.clone();
                handshakes.spawn(async move {
                    handle_handshake(
                        connecting,
                        guard,
                        handshake_timeout,
                        max_datagram_payload,
                        connection_endpoint,
                        sender,
                        ip,
                    )
                    .await;
                });
            }
            Some(joined) = handshakes.join_next(), if !handshakes.is_empty() => {
                if let Err(error) = joined {
                    tracing::debug!(%error, "handshake task failed");
                }
            }
        }
    }
}

enum HandshakeOutcome {
    Ready(quinn::Connection),
    Failed(quinn::ConnectionError),
    TimedOut,
    Expired,
}

async fn handle_handshake(
    connecting: quinn::Connecting,
    mut guard: HalfOpenGuard,
    handshake_timeout: Duration,
    max_datagram_payload: usize,
    endpoint: quinn::Endpoint,
    sender: mpsc::Sender<QuinnConnection>,
    ip: IpAddr,
) {
    let outcome = tokio::select! {
        biased;
        () = guard.expired() => HandshakeOutcome::Expired,
        result = tokio::time::timeout(handshake_timeout, connecting) => match result {
            Ok(Ok(conn)) => HandshakeOutcome::Ready(conn),
            Ok(Err(error)) => HandshakeOutcome::Failed(error),
            Err(_) => HandshakeOutcome::TimedOut,
        },
    };
    match outcome {
        HandshakeOutcome::Ready(conn) => {
            // The peer stays half-open until its `Hello` is dealt with, so the stub goes along
            // with the connection. The gate forgets it at the deadline in any case.
            let half_open = HalfOpen::new(guard.expires_at, Box::new(guard));
            let connection = QuinnConnection::new(conn, endpoint, max_datagram_payload)
                .with_half_open(half_open);
            if sender.send(connection).await.is_err() {
                tracing::debug!(peer = %ip, "listener dropped a completed connection");
            }
        }
        HandshakeOutcome::Failed(error) => {
            drop(guard);
            tracing::debug!(peer = %ip, %error, "QUIC handshake failed");
        }
        HandshakeOutcome::TimedOut => {
            drop(guard);
            tracing::debug!(peer = %ip, "QUIC handshake timed out");
        }
        HandshakeOutcome::Expired => {
            drop(guard);
            tracing::debug!(peer = %ip, "QUIC handshake stub expired");
        }
    }
}

#[derive(Debug)]
struct HalfOpenStub {
    id: u64,
    ip: IpAddr,
    expires_at: Instant,
    cancel: Option<oneshot::Sender<()>>,
}

struct HalfOpenGate {
    max_total: usize,
    max_per_ip: usize,
    timeout: Duration,
    next_id: u64,
    stubs: Vec<HalfOpenStub>,
}

impl HalfOpenGate {
    fn new(max_total: usize, max_per_ip: usize, timeout: Duration) -> Self {
        Self {
            max_total,
            max_per_ip,
            timeout,
            next_id: 0,
            stubs: Vec::new(),
        }
    }

    fn sweep(&mut self, now: Instant) {
        self.stubs.retain_mut(|stub| {
            if stub.expires_at > now {
                return true;
            }
            if let Some(cancel) = stub.cancel.take() {
                let _ = cancel.send(());
            }
            false
        });
    }

    fn try_acquire(gate: &Arc<Mutex<Self>>, ip: IpAddr, now: Instant) -> Result<HalfOpenGuard> {
        let mut state = gate.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.sweep(now);
        if state.stubs.iter().filter(|stub| stub.ip == ip).count() >= state.max_per_ip {
            return Err(NetError::HalfOpenPerIp {
                ip,
                limit: state.max_per_ip,
            });
        }
        if state.stubs.len() >= state.max_total {
            return Err(NetError::HalfOpenTotal {
                limit: state.max_total,
            });
        }
        state.next_id = state.next_id.wrapping_add(1);
        let id = state.next_id;
        let expires_at = now + state.timeout;
        let (cancel, expired) = oneshot::channel();
        state.stubs.push(HalfOpenStub {
            id,
            ip,
            expires_at,
            cancel: Some(cancel),
        });
        Ok(HalfOpenGuard {
            gate: Arc::clone(gate),
            id,
            expires_at,
            expired,
        })
    }
}

struct HalfOpenGuard {
    gate: Arc<Mutex<HalfOpenGate>>,
    id: u64,
    expires_at: Instant,
    expired: oneshot::Receiver<()>,
}

impl HalfOpenGuard {
    async fn expired(&mut self) {
        let _ = (&mut self.expired).await;
    }
}

impl Drop for HalfOpenGuard {
    fn drop(&mut self) {
        let mut state = self
            .gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.stubs.retain(|stub| stub.id != self.id);
    }
}

/// Maps a `quinn` error into [`NetError`], preserving an OS I/O source when present.
fn transport_error<E>(context: &str, error: E) -> NetError
where
    E: StdError + Send + Sync + 'static,
{
    let mut source: Option<&(dyn StdError + 'static)> = Some(&error);
    while let Some(cause) = source {
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            let source = match io.raw_os_error() {
                Some(code) => std::io::Error::from_raw_os_error(code),
                None => std::io::Error::new(io.kind(), io.to_string()),
            };
            return NetError::TransportIo {
                message: format!("{context}: {error}"),
                source,
            };
        }
        source = cause.source();
    }
    NetError::Transport(format!("{context}: {error}"))
}

/// Where a client of `server` binds: explicitly to the address family of the server, never a
/// wildcard dual-stack bind (networking.md §2.3, third-party.md gotcha 10).
fn client_bind_address(server: SocketAddr) -> SocketAddr {
    match server {
        SocketAddr::V4(_) => SocketAddr::from(([0, 0, 0, 0], 0)),
        SocketAddr::V6(_) => SocketAddr::from(([0u16; 8], 0)),
    }
}

pub(crate) fn bind_udp_socket(addr: SocketAddr) -> Result<UdpSocket> {
    let domain = if addr.is_ipv6() {
        Domain::IPV6
    } else {
        Domain::IPV4
    };
    let socket = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
    if addr.is_ipv6() {
        socket.set_only_v6(true)?;
    }
    socket.bind(&addr.into())?;
    Ok(socket.into())
}

/// What a server asks the system to keep of packets it has not read yet, and of those it has not
/// sent. With the usual 200 KB of Linux thousands of packets are lost while many join at once.
const SOCKET_BUFFER: usize = 7_500_000;

/// Asks for larger buffers. A system that gives less is told of, not an error.
fn enlarge_buffers(socket: &UdpSocket) {
    let socket = SockRef::from(socket);
    // What is refused shows in what is read back.
    let _ = socket.set_recv_buffer_size(SOCKET_BUFFER);
    let _ = socket.set_send_buffer_size(SOCKET_BUFFER);
    let received = socket.recv_buffer_size().unwrap_or(0);
    let sent = socket.send_buffer_size().unwrap_or(0);
    if received < SOCKET_BUFFER || sent < SOCKET_BUFFER {
        tracing::warn!(
            received,
            sent,
            asked = SOCKET_BUFFER,
            "the system gives smaller socket buffers: players may lose packets when many join \
             (see the server owner guide)"
        );
    } else {
        // Not under `sixm_net`, which says only warnings unless asked: the operator is to see this.
        tracing::info!(target: "sixm_socket", received, sent, "socket buffers");
    }
}

/// quinn's own connection ids have 3 random bytes, and a Retry takes one without looking whether
/// it is in use. When it is, the next packet of the new player goes to the connection that has it,
/// and the join times out: one in a few thousand with some thousand ids in use (#422). With 8
/// random bytes that does not happen. The length on the wire is the same.
fn endpoint_config() -> quinn::EndpointConfig {
    let mut endpoint = quinn::EndpointConfig::default();
    endpoint.cid_generator(|| Box::new(quinn_proto::RandomConnectionIdGenerator::new(8)));
    endpoint
}

/// Received datagrams of full size a connection keeps until they are read: what a server sends in
/// a second, with two datagrams per snapshot (networking.md §4). With room for two, a pause of
/// 100 ms lost some of them.
const RECEIVED_WAITING: usize = 72;

// What a server lets QUIC keep for one connection, so that a client that stops answering, or one
// that is not admitted yet, cannot take more (networking.md §2.4).

/// Datagrams to a client that are not sent yet: about half a second. A new one pushes the oldest
/// out. With 8 KiB, 1024 players lost more of them than with quinn's 1 MiB.
const SERVER_DATAGRAMS_TO_SEND: usize = 32 * 1024;
/// Datagrams of a client that are not read yet: half a second of state updates of full size.
const SERVER_DATAGRAMS_RECEIVED: usize = 16 * 1024;
/// Stream bytes of a client that are not read yet. It is enough for 64 net events of 4 KiB a
/// second with 250 ms of delay.
const SERVER_STREAM_RECEIVE_WINDOW: u32 = 64 * 1024;
/// Stream bytes on the way to a client. A package comes on four streams of 1.25 MB each, so with
/// 4 MiB it goes about as fast as without a bound here: 40 MB/s with 100 ms of delay.
const SERVER_SEND_WINDOW: u64 = 4 * 1024 * 1024;

/// `streams` is how many the peer may have open.
fn transport_config(config: &NetConfig, streams: u32) -> Result<quinn::TransportConfig> {
    let mut transport = quinn::TransportConfig::default();
    transport.max_concurrent_bidi_streams(streams.into());
    transport.max_concurrent_uni_streams(0u32.into());
    let idle_timeout = quinn::IdleTimeout::try_from(config.idle_timeout)
        .map_err(|error| NetError::Config(format!("invalid idle timeout: {error}")))?;
    transport.max_idle_timeout(Some(idle_timeout));
    // What arrives while this process stands still waits here. Bounded, and the oldest goes first.
    let waiting = RECEIVED_WAITING * sixm_proto::MAX_DATAGRAM_PAYLOAD;
    transport.datagram_receive_buffer_size(Some(waiting));
    Ok(transport)
}

// rustls 0.23.48 deprecates the ring-only default_provider in favour of
// providers with post-quantum support; this workspace uses quinn's rustls-ring
// feature and keeps the ring provider.
#[allow(deprecated)]
fn crypto_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn build_server_config(
    config: &NetConfig,
    identity: &ServerIdentity,
) -> Result<quinn::ServerConfig> {
    if identity.cert_chain.is_empty() {
        return Err(NetError::Config(
            "server certificate chain is empty".to_owned(),
        ));
    }
    let cert_chain = identity
        .cert_chain
        .iter()
        .cloned()
        .map(CertificateDer::from)
        .collect::<Vec<_>>();
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(identity.private_key.clone()));
    let mut tls = rustls::ServerConfig::builder_with_provider(crypto_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| NetError::Config(format!("TLS 1.3 unavailable: {error}")))?
        .with_no_client_auth()
        .with_single_cert(cert_chain, key)
        .map_err(|error| NetError::Config(format!("invalid server certificate: {error}")))?;
    tls.alpn_protocols = vec![config.alpn.clone()];
    let crypto = QuicServerConfig::try_from(tls)
        .map_err(|error| NetError::Config(format!("QUIC server crypto: {error}")))?;
    let mut server = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    let mut transport = transport_config(config, MAX_CONCURRENT_BIDI_STREAMS)?;
    transport
        .datagram_send_buffer_size(SERVER_DATAGRAMS_TO_SEND)
        .datagram_receive_buffer_size(Some(SERVER_DATAGRAMS_RECEIVED))
        .stream_receive_window(SERVER_STREAM_RECEIVE_WINDOW.into())
        .receive_window(SERVER_STREAM_RECEIVE_WINDOW.into())
        .send_window(SERVER_SEND_WINDOW);
    server.transport_config(Arc::new(transport));
    Ok(server)
}

fn build_client_config(
    config: &NetConfig,
    alpn: &[u8],
    verifier: Arc<dyn CertificateVerifier>,
) -> Result<quinn::ClientConfig> {
    let provider = crypto_provider();
    let rustls_verifier = Arc::new(RustlsVerifier {
        inner: verifier,
        provider: Arc::clone(&provider),
    });
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| NetError::Config(format!("TLS 1.3 unavailable: {error}")))?
        .dangerous()
        .with_custom_certificate_verifier(rustls_verifier)
        .with_no_client_auth();
    tls.alpn_protocols = vec![alpn.to_vec()];
    let crypto = QuicClientConfig::try_from(tls)
        .map_err(|error| NetError::Config(format!("QUIC client crypto: {error}")))?;
    let mut client = quinn::ClientConfig::new(Arc::new(crypto));
    client.transport_config(Arc::new(transport_config(config, MAX_FILE_STREAMS)?));
    Ok(client)
}

struct RustlsVerifier {
    inner: Arc<dyn CertificateVerifier>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl fmt::Debug for RustlsVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RustlsVerifier").finish_non_exhaustive()
    }
}

impl ServerCertVerifier for RustlsVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, RustlsError> {
        self.inner
            .verify(end_entity.as_ref())
            .map(|()| ServerCertVerified::assertion())
            .map_err(RustlsError::General)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, RustlsError> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, RustlsError> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Waker};
    use std::time::{Duration, Instant};

    use quinn::crypto::rustls::QuicServerConfig;
    use quinn::rustls;
    use quinn::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

    use super::{
        CertificateVerifier, HalfOpenGate, QuinnConnection, QuinnTransport, ServerIdentity,
        bind_udp_socket, build_client_config, client_bind_address, crypto_provider,
        transport_error,
    };
    use crate::NetError;
    use crate::transport::{ConnectionLike, Listener, Transport};
    use sixm_proto::limits::MAX_DATAGRAM_PAYLOAD;
    use tokio::io::AsyncWrite;

    struct AcceptTestCertificate;

    impl CertificateVerifier for AcceptTestCertificate {
        fn verify(&self, _end_entity_der: &[u8]) -> Result<(), String> {
            Ok(())
        }
    }

    #[derive(Debug)]
    struct WrappedIoError(std::io::Error);

    impl std::fmt::Display for WrappedIoError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "wrapped io error")
        }
    }

    impl std::error::Error for WrappedIoError {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&self.0)
        }
    }

    #[test]
    fn transport_error_preserves_a_win32_source_error() {
        let error = transport_error(
            "send datagram",
            WrappedIoError(std::io::Error::from_raw_os_error(10013)),
        );
        assert!(matches!(error, NetError::TransportIo { .. }));
        assert_eq!(
            error.io_error().and_then(std::io::Error::raw_os_error),
            Some(10013)
        );
    }

    #[test]
    fn a_client_binds_in_the_address_family_of_its_server() {
        for (server, bind) in [
            ("192.168.1.20:30120", "0.0.0.0:0"),
            ("127.0.0.1:30120", "0.0.0.0:0"),
            ("[fd00::20]:30120", "[::]:0"),
        ] {
            let address = client_bind_address(server.parse().expect("an address"));
            assert_eq!(address.to_string(), bind, "for {server}");
        }
    }

    #[test]
    fn ipv6_socket_bind_sets_only_v6() {
        let addr = SocketAddr::from(([0u16; 8], 0));
        let socket = match bind_udp_socket(addr) {
            Ok(socket) => socket,
            Err(NetError::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::AddrNotAvailable | std::io::ErrorKind::Unsupported
                ) =>
            {
                return;
            }
            Err(error) => panic!("bind IPv6 socket: {error}"),
        };
        assert!(socket.local_addr().expect("local address").is_ipv6());
        let socket = socket2::Socket::from(socket);
        assert!(socket.only_v6().expect("read IPV6_V6ONLY"));
    }

    #[test]
    fn half_open_gate_enforces_per_ip_and_total_caps_and_expires() {
        let gate = Arc::new(Mutex::new(HalfOpenGate::new(3, 2, Duration::from_secs(5))));
        let now = Instant::now();
        let ip_a = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
        let ip_b = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 2));

        let first = HalfOpenGate::try_acquire(&gate, ip_a, now).expect("first stub");
        let _second = HalfOpenGate::try_acquire(&gate, ip_a, now).expect("second stub");
        assert!(matches!(
            HalfOpenGate::try_acquire(&gate, ip_a, now),
            Err(NetError::HalfOpenPerIp { limit: 2, .. })
        ));

        let third = HalfOpenGate::try_acquire(&gate, ip_b, now).expect("third stub");
        assert!(matches!(
            HalfOpenGate::try_acquire(&gate, ip_b, now),
            Err(NetError::HalfOpenTotal { limit: 3 })
        ));

        // A new source gets the slot once the first stub's handshake timeout passes.
        let later = now + Duration::from_secs(5);
        let _fourth = HalfOpenGate::try_acquire(&gate, ip_b, later).expect("expired stub swept");

        drop(first);
        drop(third);
    }

    #[tokio::test]
    async fn sweeping_an_expired_stub_cancels_its_handshake() {
        let gate = Arc::new(Mutex::new(HalfOpenGate::new(4, 2, Duration::from_secs(5))));
        let now = Instant::now();
        let ip = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));

        let mut first = HalfOpenGate::try_acquire(&gate, ip, now).expect("first stub");
        let mut second = HalfOpenGate::try_acquire(&gate, ip, now).expect("second stub");
        assert!(
            tokio::time::timeout(Duration::from_millis(10), first.expired())
                .await
                .is_err(),
            "a live stub must not be cancelled"
        );

        let _later =
            HalfOpenGate::try_acquire(&gate, ip, now + Duration::from_secs(5)).expect("later stub");
        tokio::time::timeout(Duration::from_millis(100), first.expired())
            .await
            .expect("first expired stub cancelled");
        tokio::time::timeout(Duration::from_millis(100), second.expired())
            .await
            .expect("second expired stub cancelled");
    }

    /// A server and a client config that trust each other.
    fn test_configs() -> (quinn::ServerConfig, quinn::ClientConfig) {
        let certificate = rcgen::generate_simple_self_signed(vec!["sixm".to_owned()])
            .expect("generate certificate");
        let cert_der = CertificateDer::from(certificate.cert.der().to_vec());
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
            certificate.signing_key.serialize_der(),
        ));
        let mut server_tls = rustls::ServerConfig::builder_with_provider(crypto_provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .expect("TLS 1.3")
            .with_no_client_auth()
            .with_single_cert(vec![cert_der], key)
            .expect("self-signed certificate");
        server_tls.alpn_protocols = vec![sixm_proto::alpn().to_vec()];
        let server_config = quinn::ServerConfig::with_crypto(Arc::new(
            QuicServerConfig::try_from(server_tls).expect("QUIC server crypto"),
        ));
        let client_config = build_client_config(
            &crate::NetConfig::default(),
            sixm_proto::alpn(),
            Arc::new(AcceptTestCertificate),
        )
        .expect("client config");
        (server_config, client_config)
    }

    /// Connection ids from a space a test can walk through twice.
    struct Counting(Arc<std::sync::atomic::AtomicU64>);

    impl quinn::ConnectionIdGenerator for Counting {
        fn generate_cid(&mut self) -> quinn::ConnectionId {
            let next = self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            quinn::ConnectionId::new(&next.to_be_bytes())
        }

        fn cid_len(&self) -> usize {
            8
        }

        fn cid_lifetime(&self) -> Option<Duration> {
            None
        }
    }

    /// Why `endpoint_config` sets a generator: when the id of a Retry is one in use, the client
    /// that gets it never connects.
    #[tokio::test]
    async fn a_retry_with_an_id_in_use_strands_the_client() {
        let next = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let ids = Arc::clone(&next);
        let mut config = quinn::EndpointConfig::default();
        config.cid_generator(move || Box::new(Counting(Arc::clone(&ids))));
        let (server_config, client_config) = test_configs();
        let socket = UdpSocket::bind("127.0.0.1:0").expect("server socket");
        let runtime = quinn::default_runtime().expect("tokio runtime");
        let server = quinn::Endpoint::new(config, Some(server_config), socket, runtime)
            .expect("server endpoint");
        let addr = server.local_addr().expect("server address");
        let listener = server.clone();
        tokio::spawn(async move {
            let mut live = Vec::new();
            while let Some(incoming) = listener.accept().await {
                if incoming.remote_address_validated() {
                    live.push(incoming.await);
                } else {
                    incoming.retry().expect("retry");
                }
            }
        });
        let mut client = quinn::Endpoint::client("127.0.0.1:0".parse().expect("loopback"))
            .expect("client endpoint");
        client.set_default_client_config(client_config);

        let _first = client
            .connect(addr, "sixm")
            .expect("connect")
            .await
            .expect("first client");
        // Id 0 was that of the Retry, id 1 is the one the first client now sends to.
        next.store(1, std::sync::atomic::Ordering::SeqCst);
        let second = client.connect(addr, "sixm").expect("connect");
        tokio::time::timeout(Duration::from_millis(500), second)
            .await
            .expect_err("the second client reaches the connection of the first");
    }

    /// quinn's own ids carry a hash, so it drops a packet for an id it never gave. It cannot tell
    /// that of random ids, and answers with a stateless reset.
    #[tokio::test]
    async fn every_endpoint_gives_random_connection_ids() {
        let certificate = rcgen::generate_simple_self_signed(vec!["sixm".to_owned()])
            .expect("generate certificate");
        let identity = ServerIdentity::new(
            vec![certificate.cert.der().to_vec()],
            certificate.signing_key.serialize_der(),
        );
        let server = QuinnTransport::server(crate::NetConfig::default(), identity)
            .expect("server transport");
        let mut listener = server
            .listen("127.0.0.1:0".parse().expect("loopback"))
            .await
            .expect("listen");
        let addr = listener.local_addr().expect("server address");
        let client =
            QuinnTransport::client(crate::NetConfig::default(), Arc::new(AcceptTestCertificate))
                .expect("client transport");
        let (conn, _accepted) = tokio::join!(client.connect(addr, sixm_proto::alpn()), async {
            listener.accept().await
        });
        let conn = conn.expect("connect");
        let client_port = conn.endpoint.local_addr().expect("client address").port();

        // A short header packet for an id nobody has.
        let mut packet = [0x5a_u8; 64];
        packet[0] = 0x40;
        let probe = tokio::net::UdpSocket::bind("127.0.0.1:0")
            .await
            .expect("probe socket");
        for port in [addr.port(), client_port] {
            probe
                .send_to(&packet, ("127.0.0.1", port))
                .await
                .expect("send");
            let mut answer = [0; 128];
            tokio::time::timeout(Duration::from_secs(2), probe.recv_from(&mut answer))
                .await
                .expect("a stateless reset")
                .expect("receive");
        }
    }

    /// A client of a server with the limits of `QuinnTransport`, and both ends of the connection.
    async fn connected() -> (Listener<QuinnConnection>, QuinnConnection, QuinnConnection) {
        let certificate = rcgen::generate_simple_self_signed(vec!["sixm".to_owned()])
            .expect("generate certificate");
        let identity = ServerIdentity::new(
            vec![certificate.cert.der().to_vec()],
            certificate.signing_key.serialize_der(),
        );
        let server = QuinnTransport::server(crate::NetConfig::default(), identity)
            .expect("server transport");
        let mut listener = server
            .listen("127.0.0.1:0".parse().expect("loopback"))
            .await
            .expect("listen");
        let addr = listener.local_addr().expect("server address");
        let client =
            QuinnTransport::client(crate::NetConfig::default(), Arc::new(AcceptTestCertificate))
                .expect("client transport");
        let (client, server) = tokio::join!(client.connect(addr, sixm_proto::alpn()), async {
            listener.accept().await
        });
        (
            listener,
            server.expect("accepted"),
            client.expect("connect"),
        )
    }

    /// Bytes a stream takes before it makes its writer wait. No answer of the peer is read in
    /// between, since the test has one thread and this does not give it up.
    fn write_until_blocked(stream: &mut quinn::SendStream) -> usize {
        let mut context = Context::from_waker(Waker::noop());
        let mut written = 0;
        while let Poll::Ready(sent) =
            AsyncWrite::poll_write(Pin::new(&mut *stream), &mut context, &[0; 4096])
        {
            written += sent.expect("stream open");
        }
        written
    }

    #[tokio::test]
    async fn a_client_cannot_make_the_server_keep_more_than_its_limits() {
        let (_listener, server, client) = connected().await;
        let (mut stream, _answer) = client.conn.open_bi().await.expect("stream 0");
        assert_eq!(write_until_blocked(&mut stream), 64 * 1024);
        tokio::time::timeout(Duration::from_millis(100), client.conn.open_bi())
            .await
            .expect_err("a second stream");

        // 40 KB of datagrams that the server does not read.
        for _ in 0..40 {
            client
                .conn
                .send_datagram(vec![0; 1000].into())
                .expect("send");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut kept = 0;
        while let Ok(read) =
            tokio::time::timeout(Duration::from_millis(100), server.conn.read_datagram()).await
        {
            kept += read.expect("datagram").len();
        }
        assert!((1..=16 * 1024).contains(&kept), "{kept}");
    }

    #[tokio::test]
    async fn a_client_that_stops_answering_holds_what_the_server_may_send() {
        let (_listener, server, _client) = connected().await;
        // quinn takes what one datagram costs it off the space it reports.
        let space = server.conn.datagram_send_buffer_space();
        assert!((31 * 1024..=32 * 1024).contains(&space), "{space}");
        // Each stream alone takes less than the connection may send.
        let (mut streams, mut written) = (Vec::new(), 0);
        for _ in 0..crate::config::MAX_FILE_STREAMS {
            let (mut stream, answer) = server.conn.open_bi().await.expect("a file stream");
            written += write_until_blocked(&mut stream);
            streams.push((stream, answer));
        }
        assert_eq!(written, 4 * 1024 * 1024);
    }

    #[tokio::test]
    async fn negotiated_max_datagram_size_clamps_the_payload_cap() {
        let (mut server_config, client_config) = test_configs();
        let mut server_transport = quinn::TransportConfig::default();
        server_transport.datagram_receive_buffer_size(Some(900));
        server_config.transport_config(Arc::new(server_transport));
        let server_endpoint =
            quinn::Endpoint::server(server_config, "127.0.0.1:0".parse().expect("loopback"))
                .expect("server endpoint");
        let addr = server_endpoint.local_addr().expect("server address");

        let socket = UdpSocket::bind("127.0.0.1:0").expect("client socket");
        let runtime = quinn::default_runtime().expect("tokio runtime");
        let client_endpoint =
            quinn::Endpoint::new(quinn::EndpointConfig::default(), None, socket, runtime)
                .expect("client endpoint");
        let connecting = client_endpoint
            .connect_with(client_config, addr, "sixm")
            .expect("connect");
        let accept = async {
            let incoming = server_endpoint.accept().await.expect("incoming");
            incoming.await.expect("server handshake")
        };
        let (client, server) = tokio::join!(connecting, accept);
        let client = client.expect("client handshake");
        let _server = server;

        let negotiated = client
            .max_datagram_size()
            .expect("datagram support is negotiated");
        assert!(
            negotiated < MAX_DATAGRAM_PAYLOAD,
            "test needs a reduced peer maximum, got {negotiated}"
        );

        let wrapped = QuinnConnection::new(client.clone(), client_endpoint, MAX_DATAGRAM_PAYLOAD);
        assert_eq!(wrapped.max_datagram_payload(), negotiated);

        let before = client.datagram_send_buffer_space();
        let oversized = vec![0u8; negotiated + 1];
        let error = wrapped
            .send_datagram(&oversized)
            .expect_err("oversized datagram refused");
        assert!(matches!(
            error,
            NetError::DatagramTooLarge { len, cap }
                if len == negotiated + 1 && cap == negotiated
        ));
        assert_eq!(
            client.datagram_send_buffer_space(),
            before,
            "the oversized payload must not reach quinn"
        );
    }
}
