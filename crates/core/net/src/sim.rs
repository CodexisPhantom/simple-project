//! A slow and lossy link in front of a real transport, for bot runs and tests.
//!
//! [`SimTransport`] sits at the [`Transport`] seam, so nothing above it knows. Datagrams are
//! delayed, lost and duplicated. Streams and the end of a connection are only delayed: QUIC turns
//! a loss there into a later delivery, which this does not imitate.
//!
//! What happens to the n-th datagram of a direction depends on the seed and on n alone, so a run
//! can be repeated. Datagrams are never reordered.

use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use sixm_telemetry::{Clock, MonotonicUs};
use tokio::sync::Notify;
use tokio::task::AbortHandle;

use crate::datagram::Datagram;
use crate::record::{ConnectionRecorder, RecordHandle, RecordKind};
use crate::stream::Stream;
use crate::transport::{Closed, ConnectionLike, HalfOpen, Listener, ListenerBackend, Transport};
use crate::{NetError, Result};

mod link;
mod pipe;

use link::Link;
pub use link::LinkConfig;

/// Both directions of a simulated link, as the side that uses it sees them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimConfig {
    /// From this side to the peer.
    pub up: LinkConfig,
    /// From the peer to this side.
    pub down: LinkConfig,
    /// Decides which datagrams are lost, late or doubled. It belongs next to the results of a run.
    pub seed: u64,
}

impl SimConfig {
    /// A link with half of `rtt` and the same `loss` in each direction.
    pub fn symmetric(rtt: Duration, loss: f64, seed: u64) -> Self {
        let link = LinkConfig {
            delay: rtt / 2,
            loss,
            ..LinkConfig::default()
        };
        Self {
            up: link,
            down: link,
            seed,
        }
    }

    /// The link of the M3 and D1 exit runs: 100 ms RTT and 1 % loss (ADR-0001).
    pub fn exit_run(seed: u64) -> Self {
        Self::symmetric(Duration::from_millis(100), 0.01, seed)
    }
}

/// A transport whose connections go through a simulated link.
///
/// Only one side of a connection should use it: two would add their delays.
pub struct SimTransport<T> {
    inner: T,
    config: SimConfig,
    clock: Arc<dyn Clock>,
    recorder: Option<RecordHandle>,
}

impl<T: Transport> SimTransport<T> {
    /// Puts the link of `config` in front of `inner`.
    pub fn new(inner: T, config: SimConfig, clock: Arc<dyn Clock>) -> Self {
        Self {
            inner,
            config,
            clock,
            recorder: None,
        }
    }

    /// Records the connections that are made from now on as the side above sees them: what the
    /// link loses on the way in is not in the recording, and what it loses on the way out is.
    /// `inner` must not record as well.
    pub fn with_recorder(mut self, recorder: RecordHandle) -> Self {
        self.recorder = Some(recorder);
        self
    }
}

impl<T: Transport> Transport for SimTransport<T> {
    type Conn = SimConnection<T::Conn>;

    async fn listen(&self, addr: SocketAddr) -> Result<Listener<Self::Conn>> {
        Ok(Listener::new(Box::new(SimListener {
            inner: self.inner.listen(addr).await?,
            config: self.config,
            clock: Arc::clone(&self.clock),
            recorder: self.recorder.clone(),
        })))
    }

    async fn connect(&self, addr: SocketAddr, alpn: &[u8]) -> Result<Self::Conn> {
        let connection = self.inner.connect(addr, alpn).await?;
        let clock = Arc::clone(&self.clock);
        let recorder = self.recorder.as_ref().map(RecordHandle::connection);
        Ok(SimConnection::new(connection, self.config, clock, recorder))
    }
}

struct SimListener<C> {
    inner: Listener<C>,
    config: SimConfig,
    clock: Arc<dyn Clock>,
    recorder: Option<RecordHandle>,
}

impl<C: ConnectionLike> ListenerBackend<SimConnection<C>> for SimListener<C> {
    fn accept(&mut self) -> Pin<Box<dyn Future<Output = Result<SimConnection<C>>> + Send + '_>> {
        Box::pin(async {
            let connection = self.inner.accept().await?;
            let clock = Arc::clone(&self.clock);
            let recorder = self.recorder.as_ref().map(RecordHandle::connection);
            Ok(SimConnection::new(connection, self.config, clock, recorder))
        })
    }

    fn local_addr(&self) -> Result<SocketAddr> {
        self.inner.local_addr()
    }
}

/// One direction, shared by the end that fills it and the end that empties it.
struct Direction {
    link: Mutex<Link>,
    filled: Notify,
    clock: Arc<dyn Clock>,
}

impl Direction {
    fn new(link: Link, clock: &Arc<dyn Clock>) -> Arc<Self> {
        Arc::new(Self {
            link: Mutex::new(link),
            filled: Notify::new(),
            clock: Arc::clone(clock),
        })
    }

    fn push(&self, datagram: Datagram) {
        let now = self.clock.monotonic_us();
        self.lock().push(now, datagram);
        self.filled.notify_waiters();
    }

    /// Waits for the next datagram to arrive. Dropping the future loses none.
    async fn next(&self) -> Datagram {
        loop {
            // Made before the look at the link, so that no push falls between the two.
            let filled = self.filled.notified();
            let due = {
                let mut link = self.lock();
                if let Some(datagram) = link.pop_due(self.clock.monotonic_us()) {
                    return datagram;
                }
                link.next_due()
            };
            match due {
                Some(due) => pipe::sleep_until(self.clock.as_ref(), due).await,
                None => filled.await,
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Link> {
        self.link.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The tasks of a connection, stopped with its last handle. A direct direction has none.
struct Tasks {
    sending: Option<AbortHandle>,
    receiving: Option<AbortHandle>,
}

impl Tasks {
    /// Whether datagrams to send go through the link. Once the connection has ended they go
    /// straight to it, for the error it gives.
    fn sending(&self) -> bool {
        self.sending
            .as_ref()
            .is_some_and(|task| !task.is_finished())
    }
}

impl Drop for Tasks {
    fn drop(&mut self) {
        let tasks = [&self.sending, &self.receiving];
        tasks.into_iter().flatten().for_each(AbortHandle::abort);
    }
}

async fn send_all(connection: impl ConnectionLike, up: Arc<Direction>) {
    loop {
        let datagram = tokio::select! {
            datagram = up.next() => datagram,
            _ = connection.closed() => return,
        };
        match connection.send_datagram(datagram.as_slice()) {
            Ok(()) => {}
            // The path can carry less than when the datagram was accepted.
            Err(error @ NetError::DatagramTooLarge { .. }) => {
                tracing::debug!(%error, "a delayed datagram was lost");
            }
            Err(_) => return,
        }
    }
}

async fn receive_all(connection: impl ConnectionLike, down: Arc<Direction>) {
    loop {
        match connection.recv_datagram().await {
            Ok(datagram) => down.push(datagram),
            Err(error @ NetError::DatagramTooLarge { .. }) => {
                tracing::debug!(%error, "a received datagram was lost");
            }
            Err(_) => return,
        }
    }
}

/// A connection that goes through a simulated link.
#[derive(Clone)]
pub struct SimConnection<C> {
    inner: C,
    config: SimConfig,
    up: Arc<Direction>,
    down: Arc<Direction>,
    tasks: Arc<Tasks>,
    recorder: Option<ConnectionRecorder>,
    /// When this side hears that the peer closed. Kept, because who waits for it may stop and wait
    /// again in every tick.
    closed_at: Arc<OnceLock<MonotonicUs>>,
}

impl<C: ConnectionLike> SimConnection<C> {
    /// Must run inside a tokio runtime, like the connection it wraps.
    fn new(
        inner: C,
        config: SimConfig,
        clock: Arc<dyn Clock>,
        recorder: Option<ConnectionRecorder>,
    ) -> Self {
        let up = Direction::new(Link::new(config.up, config.seed), &clock);
        // Another stream of random numbers for the other direction.
        let down = Direction::new(Link::new(config.down, !config.seed), &clock);

        let sending = (!config.up.is_direct())
            .then(|| tokio::spawn(send_all(inner.clone(), Arc::clone(&up))).abort_handle());
        let receiving = (!config.down.is_direct())
            .then(|| tokio::spawn(receive_all(inner.clone(), Arc::clone(&down))).abort_handle());
        Self {
            inner,
            config,
            up,
            down,
            tasks: Arc::new(Tasks { sending, receiving }),
            recorder,
            closed_at: Arc::default(),
        }
    }

    fn record(&self, kind: RecordKind, payload: &[u8]) {
        if let Some(recorder) = &self.recorder {
            recorder.record(kind, payload);
        }
    }

    async fn receive(&self) -> Result<Datagram> {
        if self.tasks.receiving.is_none() {
            return self.inner.recv_datagram().await;
        }
        tokio::select! {
            biased;
            datagram = self.down.next() => Ok(datagram),
            // It has ended, so this gives the error that says how.
            _ = self.closed() => self.inner.recv_datagram().await,
        }
    }

    fn delayed(&self, stream: Stream) -> Stream {
        let (up, down) = (self.config.up.delay, self.config.down.delay);
        let clock = &self.up.clock;
        let delayed = stream.map_io(|reader, writer| {
            (
                pipe::delay_reader(reader, down, clock),
                pipe::delay_writer(writer, up, clock),
            )
        });
        delayed.recorded(self.recorder.clone())
    }
}

impl<C: ConnectionLike> ConnectionLike for SimConnection<C> {
    fn max_datagram_payload(&self) -> usize {
        self.inner.max_datagram_payload()
    }

    fn send_datagram(&self, payload: &[u8]) -> Result<()> {
        if self.tasks.sending() {
            let max = self.inner.max_datagram_payload();
            self.up.push(Datagram::from_slice(payload, max)?);
        } else {
            self.inner.send_datagram(payload)?;
        }
        self.record(RecordKind::DatagramOut, payload);
        Ok(())
    }

    async fn recv_datagram(&self) -> Result<Datagram> {
        let datagram = self.receive().await?;
        self.record(RecordKind::DatagramIn, datagram.as_slice());
        Ok(datagram)
    }

    async fn open_stream(&self) -> Result<Stream> {
        Ok(self.delayed(self.inner.open_stream().await?))
    }

    async fn accept_stream(&self) -> Result<Stream> {
        Ok(self.delayed(self.inner.accept_stream().await?))
    }

    fn remote_address(&self) -> SocketAddr {
        self.inner.remote_address()
    }

    fn rtt(&self) -> Duration {
        self.inner.rtt() + self.config.up.delay + self.config.down.delay
    }

    fn close_with(&self, code: u32, reason: &str) {
        self.inner.close_with(code, reason);
    }

    /// Later than the last message the peer sent before it closed, as on a real link.
    async fn closed(&self) -> Closed {
        let closed = self.inner.closed().await;
        if closed != Closed::Locally {
            let clock = self.down.clock.as_ref();
            let LinkConfig { delay, jitter, .. } = self.config.down;
            let heard = || link::after(clock.monotonic_us(), delay + jitter);
            pipe::sleep_until(clock, *self.closed_at.get_or_init(heard)).await;
        }
        closed
    }

    fn take_half_open(&self) -> Option<HalfOpen> {
        self.inner.take_half_open()
    }
}
