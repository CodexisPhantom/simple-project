//! What connects the network task of one client to the simulation thread.
//!
//! Neither side ever waits for the other. The simulation drops the snapshots a client is too slow
//! for, and ends the session of one that does not read its control stream: a lost
//! `EntitySpawned` would leave the two ends with different handles.
//!
//! The packages of a client are a matter of its network task alone (networking.md §4.2): the
//! simulation says what there is to have, and never sees who asks for it.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::convert::Infallible;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use sixm_common::SessionId;
use sixm_net::handshake::{CLOSE_KICKED, CLOSE_TOO_SLOW, CLOSE_VALIDATION};
use sixm_net::inbox::{Inbox, InboxWriter, inbox};
use sixm_net::queue::{Consumer, Producer, PushError, queue};
use sixm_net::{Closed, ConnectionLike, NetError, Stream, StreamReader, StreamWriter};
use sixm_proto::limits::{MAX_CONTROL_BACKLOG, MAX_CONTROL_FRAME, MAX_DATAGRAM_PAYLOAD};
use sixm_proto::{ControlMessage, LeaveReason, encode_control, read_control};
use sixm_resources::config::TRANSFER_STALL;
use sixm_resources::{Offer, Uploads};
use sixm_scripting::Violation;
use sixm_security::Principal;
use sixm_telemetry::Clock;
use sixm_telemetry::metrics::Counter;
use tokio::sync::oneshot;
use tokio::sync::oneshot::error::TryRecvError;
use tokio::sync::watch;

/// Control messages one client may have waiting to be written, without what a join keeps back.
pub(crate) const CONTROL_QUEUE: usize = 128;
/// Datagrams that may wait to be sent: a few ticks of them.
const DATAGRAM_QUEUE: usize = 32;
/// The datagrams of a client are slices of two buffers of this size, filled in turn: what is in one
/// was sent long ago when its turn comes again. One holds what a few ticks take.
const DATAGRAM_ARENA: usize = 8 * 1024;
/// Received control messages that may wait for the next tick.
const MESSAGE_QUEUE: usize = 64;
/// How long to wait for the next tick to make room in a queue.
const RETRY: Duration = Duration::from_millis(5);
/// How long a failed stream waits for the connection to say how it ended.
const CLOSE_REASON_WAIT: Duration = Duration::from_millis(500);
/// How often the round trip is read.
const PING_PERIOD: Duration = Duration::from_secs(1);

/// Why the server ends a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ending {
    /// The client broke the rules too often.
    Validation,
    /// It sent net events that break a rule too often.
    Events(Violation),
    /// The client does not read its control stream.
    TooSlow,
    /// There is no room for its ped.
    WorldFull,
    /// A script wants it gone, and says why.
    Kicked(String),
}

impl Ending {
    fn code(self) -> (u32, Cow<'static, str>) {
        let (code, reason) = match self {
            Self::Kicked(reason) => return (CLOSE_KICKED, reason.into()),
            Self::Validation => (CLOSE_VALIDATION, "too many rejected updates"),
            Self::Events(Violation::Rate) => (CLOSE_VALIDATION, "too many net events"),
            Self::Events(Violation::Schema) => (CLOSE_VALIDATION, "event schema violations"),
            Self::TooSlow => (CLOSE_TOO_SLOW, "control stream not read"),
            Self::WorldFull => (0, "the world is full"),
        };
        (code, reason.into())
    }

    /// What the other players are told.
    fn leave_reason(&self) -> LeaveReason {
        match self {
            Self::Validation | Self::Events(_) => LeaveReason::Validation,
            Self::TooSlow | Self::WorldFull => LeaveReason::Timeout,
            Self::Kicked(_) => LeaveReason::Kicked,
        }
    }
}

/// The last round trip of a client, as its network task measured it.
#[derive(Debug, Default)]
pub struct Ping(AtomicU32);

impl Ping {
    /// In milliseconds, 0 before the first measurement.
    pub fn ms(&self) -> u32 {
        self.0.load(Ordering::Relaxed)
    }

    fn note(&self, rtt: Duration) {
        let ms = u32::try_from(rtt.as_millis()).unwrap_or(u32::MAX);
        self.0.store(ms, Ordering::Relaxed);
    }
}

/// What waits for the control stream of a client.
#[derive(Clone, Debug)]
pub enum Outbound {
    /// A message for this client alone. Its network task packs it.
    One(ControlMessage),
    /// The bytes of a message that many get, packed once.
    Packed(Arc<[u8]>),
}

/// The side of the simulation. Dropping it closes the connection.
pub struct ClientLink {
    pub session: SessionId,
    /// The session the same player left a moment ago.
    pub previous: Option<SessionId>,
    pub name: String,
    /// Who it is for the operator's rules.
    pub principal: Principal,
    pub inbox: Inbox,
    pub messages: Consumer<ControlMessage>,
    pub ping: Arc<Ping>,
    /// Bytes of datagrams the simulation gave it since it last wrote down the bandwidth.
    pub sent: u64,
    control: Producer<Outbound>,
    /// What `control` had no room for, oldest first. It takes memory only while something waits.
    backlog: VecDeque<Outbound>,
    datagrams: Producer<Bytes>,
    /// Where the next datagrams go, and the buffer that is full.
    arena: BytesMut,
    spare: BytesMut,
    ending: Option<oneshot::Sender<Ending>>,
    left: oneshot::Receiver<LeaveReason>,
    gone: Option<LeaveReason>,
}

impl ClientLink {
    /// Queues a message for the control stream. A join says more at once than the queue holds, so
    /// the rest waits here. A client with too much of it has lost its session.
    pub fn tell(&mut self, message: ControlMessage) {
        self.queue_control(Outbound::One(message));
    }

    /// [`tell`](Self::tell) with a message that was packed once for all who get it.
    pub fn tell_packed(&mut self, message: Arc<[u8]>) {
        self.queue_control(Outbound::Packed(message));
    }

    fn queue_control(&mut self, message: Outbound) {
        let message = match self.backlog.is_empty() {
            true => match self.control.try_push(message) {
                Err(PushError::Full(message)) => message,
                _ => return,
            },
            // Behind those that wait: the order is what gives entities their handles.
            false => message,
        };
        if self.backlog.len() < MAX_CONTROL_BACKLOG - CONTROL_QUEUE {
            self.backlog.push_back(message);
        } else {
            self.end(Ending::TooSlow);
        }
    }

    /// Queues what waits, as far as there is room. To be called every tick.
    pub fn flush(&mut self) {
        while let Some(message) = self.backlog.pop_front() {
            if let Err(PushError::Full(message)) = self.control.try_push(message) {
                self.backlog.push_front(message);
                return;
            }
        }
        // The room a join took is given back.
        self.backlog = VecDeque::new();
    }

    /// Queues a datagram, or drops it when too many wait.
    pub fn send(&mut self, bytes: &[u8]) {
        debug_assert!(bytes.len() <= MAX_DATAGRAM_PAYLOAD, "{}", bytes.len());
        if self.arena.capacity() < bytes.len() {
            std::mem::swap(&mut self.arena, &mut self.spare);
            // From its start again, without an allocation, if its datagrams are gone.
            self.arena.reserve(DATAGRAM_ARENA);
        }
        self.arena.extend_from_slice(bytes);
        self.datagrams.push(self.arena.split().freeze());
    }

    /// Ends the session. The first reason counts.
    pub fn end(&mut self, ending: Ending) {
        if let Some(sender) = self.ending.take() {
            self.gone.get_or_insert(ending.leave_reason());
            // The connection may have ended by itself in the meantime.
            let _ = sender.send(ending);
        }
    }

    /// Whether the session is over, and why.
    pub fn gone(&mut self) -> Option<LeaveReason> {
        if self.gone.is_none() {
            self.gone = match self.left.try_recv() {
                Ok(reason) => Some(reason),
                // Its network task ended without a word.
                Err(TryRecvError::Closed) => Some(LeaveReason::Timeout),
                Err(TryRecvError::Empty) => None,
            };
        }
        self.gone
    }
}

/// The side of the network task. Dropping it takes the player out of the world.
pub struct NetLink {
    pub inbox: InboxWriter,
    pub messages: Producer<ControlMessage>,
    pub control: Consumer<Outbound>,
    pub datagrams: Consumer<Bytes>,
    pub ending: oneshot::Receiver<Ending>,
    pub left: oneshot::Sender<LeaveReason>,
    pub ping: Arc<Ping>,
    pub offers: watch::Receiver<Arc<Offer>>,
    session: SessionId,
}

fn datagram_buffer() -> BytesMut {
    let mut buffer = BytesMut::with_capacity(DATAGRAM_ARENA);
    // The first split of a buffer allocates what its parts share: now, and not in a tick.
    drop(buffer.split());
    buffer
}

/// Connects a new session. `offers` are the packages clients get, and `dropped` counts the
/// datagrams lost in between.
pub fn link(
    session: SessionId,
    previous: Option<SessionId>,
    name: String,
    principal: Principal,
    clock: Arc<dyn Clock>,
    offers: watch::Receiver<Arc<Offer>>,
    dropped: Counter,
) -> (ClientLink, NetLink) {
    let (inbox_writer, inbox) = inbox(clock, dropped);
    let (to_simulation, messages) = queue(MESSAGE_QUEUE, dropped);
    let (control, control_out) = queue(CONTROL_QUEUE, dropped);
    let (datagrams, datagrams_out) = queue(DATAGRAM_QUEUE, dropped);
    let (ending, ending_out) = oneshot::channel();
    let (left, left_out) = oneshot::channel();
    let ping = Arc::new(Ping::default());
    let client = ClientLink {
        session,
        previous,
        name,
        principal,
        inbox,
        messages,
        ping: Arc::clone(&ping),
        sent: 0,
        control,
        backlog: VecDeque::new(),
        datagrams,
        arena: datagram_buffer(),
        spare: datagram_buffer(),
        ending: Some(ending),
        left: left_out,
        gone: None,
    };
    let net = NetLink {
        inbox: inbox_writer,
        messages: to_simulation,
        control: control_out,
        datagrams: datagrams_out,
        ending: ending_out,
        left,
        ping,
        offers,
        session,
    };
    (client, net)
}

impl NetLink {
    /// Moves bytes and messages between the connection and the simulation until either ends the
    /// session.
    pub async fn run<C: ConnectionLike>(self, conn: &C, stream: Stream) -> Closed {
        let (reader, writer) = stream.split();
        let uploads = Mutex::new(Uploads::new(conn, TRANSFER_STALL));
        let (code, reason) = tokio::select! {
            closed = conn.closed() => return leave(self.left, closed),
            ending = self.ending => ending.map_or((0, "server stopping".into()), Ending::code),
            error = read_messages(reader, self.messages, &uploads, self.session) => (0, error.into()),
            error = write_messages(writer, self.control, self.offers, &uploads) => (0, error.into()),
            // Neither ends the session: `closed` and `ending` say why it is over.
            never = receive_datagrams(conn, self.inbox) => match never {},
            never = send_datagrams(conn, self.datagrams) => match never {},
            never = measure(conn, &self.ping) => match never {},
        };
        conn.close_with(code, &reason);
        leave(self.left, conn.closed().await)
    }
}

/// Tells the simulation how the connection ended.
fn leave(left: oneshot::Sender<LeaveReason>, closed: Closed) -> Closed {
    let reason = match closed {
        Closed::ByPeer { .. } => LeaveReason::Quit,
        Closed::Locally | Closed::Lost(_) => LeaveReason::Timeout,
    };
    // It may know already, or have stopped.
    let _ = left.send(reason);
    closed
}

/// Reads the control stream until it fails, and returns what to say then.
async fn read_messages(
    mut reader: StreamReader,
    messages: Producer<ControlMessage>,
    uploads: &Mutex<Uploads>,
    session: SessionId,
) -> &'static str {
    let mut frame = [0; MAX_CONTROL_FRAME];
    loop {
        let len = match reader.read_frame(&mut frame).await {
            Ok(len) => len,
            Err(error) => {
                return stream_lost(&error).await;
            }
        };
        let message = match read_control(&frame[..len]) {
            Ok(message) => message,
            Err(error) => {
                tracing::warn!(%error, "malformed control message");
                return "malformed control message";
            }
        };
        if let Some(message) = about_packages(message, uploads, session) {
            push(&messages, message).await;
        }
    }
}

/// Does what a client says of packages, and returns any other message.
fn about_packages(
    message: ControlMessage,
    uploads: &Mutex<Uploads>,
    session: SessionId,
) -> Option<ControlMessage> {
    let mut uploads = uploads.lock().unwrap_or_else(PoisonError::into_inner);
    match message {
        ControlMessage::ResourceWantList { wants } => {
            let refused = uploads.want(&wants);
            if refused > 0 {
                tracing::debug!(
                    session = session.0,
                    refused,
                    "asked for files it cannot have"
                );
            }
        }
        ControlMessage::ResourceTransferFailed(failure) => {
            let file = failure.file.as_deref();
            if let Some(text) = uploads.failed(&failure.digest, file, &failure.reason) {
                tracing::warn!(session = session.0, "a client does without {text}");
            }
        }
        other => return Some(other),
    }
    None
}

/// Writes to the control stream until it fails, and returns what to say then. The client hears of
/// the packages first, and again when there are others.
async fn write_messages(
    mut writer: StreamWriter,
    mut control: Consumer<Outbound>,
    mut offers: watch::Receiver<Arc<Offer>>,
    uploads: &Mutex<Uploads>,
) -> &'static str {
    offers.mark_changed();
    loop {
        let messages = tokio::select! {
            Ok(()) = offers.changed() => {
                let offer = Arc::clone(&offers.borrow_and_update());
                let mut uploads = uploads.lock().unwrap_or_else(PoisonError::into_inner);
                uploads.offer(&offer)
            }
            message = control.recv() => {
                let Some(first) = message else { break };
                match write_waiting(&mut writer, first, &mut control).await {
                    Ok(()) => continue,
                    Err(error) => return stream_lost(&error).await,
                }
            }
        };
        for message in messages {
            if let Err(error) = writer.write_control(&message).await {
                return stream_lost(&error).await;
            }
        }
    }
    // The simulation let go of the client, and `ending` says why.
    std::future::pending().await
}

/// Writes `first` and all that waits behind it in one go.
async fn write_waiting(
    writer: &mut StreamWriter,
    first: Outbound,
    control: &mut Consumer<Outbound>,
) -> Result<(), NetError> {
    for message in std::iter::once(first).chain(control.drain()) {
        match message {
            Outbound::One(message) => writer.gather(&encode_control(&message)?)?,
            Outbound::Packed(bytes) => writer.gather(&bytes)?,
        }
    }
    writer.write_gathered().await
}

/// A stream fails when its connection ends, and may tell so first. Waits for `closed`, which knows
/// whether the client said goodbye: closing from this side would hide it.
async fn stream_lost(error: &NetError) -> &'static str {
    tracing::debug!(%error, "control stream lost");
    tokio::time::sleep(CLOSE_REASON_WAIT).await;
    "control stream lost"
}

/// Reads the round trip of the connection, forever.
async fn measure<C: ConnectionLike>(conn: &C, ping: &Ping) -> Infallible {
    loop {
        ping.note(conn.rtt());
        tokio::time::sleep(PING_PERIOD).await;
    }
}

async fn receive_datagrams<C: ConnectionLike>(conn: &C, mut inbox: InboxWriter) -> Infallible {
    loop {
        match conn.recv_datagram().await {
            Ok(datagram) => inbox.receive(datagram),
            // No client of ours sends one.
            Err(NetError::DatagramTooLarge { .. }) => {}
            Err(_) => return std::future::pending().await,
        }
    }
}

async fn send_datagrams<C: ConnectionLike>(conn: &C, mut datagrams: Consumer<Bytes>) -> Infallible {
    while let Some(datagram) = datagrams.recv().await {
        if let Err(error) = conn.send_datagram_bytes(datagram) {
            tracing::debug!(%error, "datagram not sent");
        }
    }
    std::future::pending().await
}

/// Queues a message that must not be lost. The simulation empties the queue once per tick.
pub async fn push<T>(queue: &Producer<T>, mut message: T) {
    while let Err(PushError::Full(back)) = queue.try_push(message) {
        message = back;
        tokio::time::sleep(RETRY).await;
    }
}
