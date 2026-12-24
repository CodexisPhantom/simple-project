//! The transport replacement seam (D16): `Transport`, `ConnectionLike` and
//! `Listener`.
//!
//! `quic.rs` implements these traits; no type from `quinn` appears here, so the
//! M9 transport decision can replace the implementation without touching
//! `sixm-proto`, `sixm-sync` or `sixm-world`.

use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::time::{Duration, Instant};

use bytes::Bytes;

use crate::Result;
use crate::datagram::Datagram;
use crate::stream::Stream;

/// Factory for server listeners and client connections.
pub trait Transport: Send + Sync + 'static {
    /// The connection handle type this transport yields.
    type Conn: ConnectionLike;

    /// Binds a listener on `addr`.
    fn listen(&self, addr: SocketAddr)
    -> impl Future<Output = Result<Listener<Self::Conn>>> + Send;

    /// Connects to `addr` with the given ALPN protocol identifier.
    fn connect(
        &self,
        addr: SocketAddr,
        alpn: &[u8],
    ) -> impl Future<Output = Result<Self::Conn>> + Send;
}

/// One established connection: unreliable datagrams plus reliable streams.
pub trait ConnectionLike: Send + Sync + Clone + 'static {
    /// The effective datagram payload cap: the configured cap clamped to the
    /// peer's negotiated maximum.
    fn max_datagram_payload(&self) -> usize;

    /// Sends one unreliable datagram, refusing payloads over
    /// [`max_datagram_payload`](Self::max_datagram_payload) before they reach
    /// the transport.
    fn send_datagram(&self, payload: &[u8]) -> Result<()>;

    /// [`send_datagram`](Self::send_datagram) for a caller that has the payload as [`Bytes`], which
    /// the transport may keep instead of a copy.
    fn send_datagram_bytes(&self, payload: Bytes) -> Result<()> {
        self.send_datagram(&payload)
    }

    /// Receives one unreliable datagram into fixed buffer storage.
    fn recv_datagram(&self) -> impl Future<Output = Result<Datagram>> + Send;

    /// Opens a new reliable bidirectional stream with length-prefixed framing.
    fn open_stream(&self) -> impl Future<Output = Result<Stream>> + Send;

    /// Accepts the next reliable bidirectional stream from the peer.
    fn accept_stream(&self) -> impl Future<Output = Result<Stream>> + Send;

    /// The peer's socket address.
    fn remote_address(&self) -> SocketAddr;

    /// The round trip as the transport measures it now.
    fn rtt(&self) -> Duration;

    /// Closes the connection with an application code. Whatever is still queued is dropped, so
    /// call [`Stream::finish`] first to deliver a last message.
    fn close_with(&self, code: u32, reason: &str);

    /// Waits until the connection is closed, by either side or by the network.
    fn closed(&self) -> impl Future<Output = Closed> + Send;

    /// Takes the half-open stub the listener charged this connection for, if it still has one.
    ///
    /// The handshake holds it until the peer is admitted or refused, so that a peer which never
    /// sends its `Hello` keeps counting against the caps of networking.md §2.4.
    fn take_half_open(&self) -> Option<HalfOpen> {
        None
    }
}

/// How a connection ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Closed {
    /// The peer closed it with an application code.
    ByPeer {
        /// The code of its `CONNECTION_CLOSE`.
        code: u64,
        /// The reason sent with it.
        reason: String,
    },
    /// This side closed it.
    Locally,
    /// It timed out, was reset or broke the transport protocol.
    Lost(String),
}

/// A held slot of the half-open caps. Dropping it frees the slot.
pub struct HalfOpen {
    deadline: Instant,
    _slot: Box<dyn Send>,
}

impl HalfOpen {
    pub(crate) fn new(deadline: Instant, slot: Box<dyn Send>) -> Self {
        Self {
            deadline,
            _slot: slot,
        }
    }

    /// When the handshake must be complete, counted from the first packet of the peer.
    pub fn deadline(&self) -> Instant {
        self.deadline
    }
}

/// A bound server listener yielding established connections.
pub struct Listener<C> {
    inner: Box<dyn ListenerBackend<C>>,
}

impl<C> Listener<C> {
    pub(crate) fn new(inner: Box<dyn ListenerBackend<C>>) -> Self {
        Self { inner }
    }

    /// Waits for the next accepted connection. Connections refused at accept
    /// time (unvalidated, over the half-open cap, or failing the TLS handshake)
    /// are skipped and never yielded.
    ///
    /// This future is cancellation safe: dropping it does not lose a connection
    /// that was already handed to the listener.
    pub fn accept(&mut self) -> impl Future<Output = Result<C>> + Send + '_ {
        self.inner.accept()
    }

    /// The address the listener is bound to.
    pub fn local_addr(&self) -> Result<SocketAddr> {
        self.inner.local_addr()
    }
}

pub(crate) trait ListenerBackend<C>: Send {
    fn accept(&mut self) -> Pin<Box<dyn Future<Output = Result<C>> + Send + '_>>;

    fn local_addr(&self) -> Result<SocketAddr>;
}
