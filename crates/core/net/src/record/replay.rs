//! Plays a client recording back through the transport seam (observability.md §7.5).
//!
//! The driver holds a [`Replay`] and releases the recorded inbound records one by one with
//! [`Replay::step`]; the pipeline under test holds a [`ReplayTransport`] and cannot tell it from
//! the network. What the pipeline sends is compared with what was sent during the recording. A
//! difference never stops the replay: it is what the [`ReplayOutcome`] reports.
//!
//! Nothing here reads a clock. Each [`Step`] says how much recorded time passed, and the driver
//! moves its `VirtualClock` by that much before it lets the pipeline run.

use std::collections::VecDeque;
use std::fmt;
use std::io::{BufReader, Read};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use sixm_proto::limits::TARGET_DATAGRAM_PAYLOAD;
use tokio::sync::watch;

use super::format::{RecordKind, marked_connection};
use super::{CaptureRole, RecordError, RecordHeader, RecordReader};
use crate::datagram::{Datagram, send_datagram_checked};
use crate::error::{NetError, Result};
use crate::stream::Stream;
use crate::transport::{Closed, ConnectionLike, Listener, Transport};

mod stream;

/// Connections one recording may hold. A client makes a few; more is a damaged marker, which must
/// not decide how much memory is taken.
const MAX_CONNECTIONS: u32 = 1_024;

/// One inbound record that the pipeline may now receive, or one reading of its clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// The tick it was recorded on.
    pub tick: u32,
    /// Microseconds between the start of the recording and this record.
    pub time_us: u64,
    /// Microseconds since the step before: what to advance the clock by.
    pub elapsed_us: i64,
    /// [`RecordKind::DatagramIn`], [`RecordKind::StreamIn`], or [`RecordKind::Clock`] where the
    /// pipeline read its clock and got this time.
    pub kind: RecordKind,
    /// The connection it belongs to, in the order the client made them.
    pub connection: u32,
}

/// Where the pipeline first did something else than during the recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Divergence {
    /// The tick of the recorded record. For a record that was never recorded, the tick the replay
    /// had reached.
    pub tick: u32,
    /// [`RecordKind::DatagramOut`] or [`RecordKind::StreamOut`].
    pub kind: RecordKind,
    /// The first payload byte that differs.
    pub offset: usize,
    /// Length of the recorded payload; `None` if the pipeline sent one record too many.
    pub recorded_len: Option<usize>,
    /// Length of the payload the pipeline sent; `None` if it sent nothing.
    pub produced_len: Option<usize>,
}

impl fmt::Display for Divergence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "tick {}, {:?}: ", self.tick, self.kind)?;
        match (self.recorded_len, self.produced_len) {
            (Some(recorded), Some(produced)) => write!(
                f,
                "byte {} differs ({recorded} bytes recorded, {produced} sent)",
                self.offset
            ),
            (Some(recorded), None) => write!(f, "{recorded} recorded bytes were not sent"),
            (None, produced) => write!(
                f,
                "{} bytes sent that were not recorded",
                produced.unwrap_or(0)
            ),
        }
    }
}

/// The result of a replay. The same file through the same pipeline gives the same outcome.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReplayOutcome {
    /// Inbound records released to the pipeline.
    pub delivered: u64,
    /// Outbound records the pipeline produced.
    pub produced: u64,
    /// Outbound records that differ, are missing, or were not recorded.
    pub divergences: u64,
    /// The first of them, in the order of the file.
    pub first: Option<Divergence>,
    /// FNV-1a over everything the pipeline sent.
    pub output_digest: u64,
}

/// A record of the file.
struct Record {
    kind: RecordKind,
    connection: u32,
    tick: u32,
    time_us: u64,
    payload: Box<[u8]>,
}

/// One direction and kind of one connection: what was recorded, and what came out so far.
struct Outbound {
    /// Indices of the recorded records still to be matched.
    recorded: VecDeque<usize>,
    produced: u64,
    digest: Fnv,
}

struct Connection {
    /// Released datagrams the pipeline has not received yet.
    datagrams: VecDeque<usize>,
    stream: stream::Inbound,
    datagram_out: Outbound,
    stream_out: Outbound,
    stream_taken: bool,
    closed_locally: bool,
}

struct State {
    records: Vec<Record>,
    /// The next record [`Replay::step`] looks at.
    next: usize,
    tick: u32,
    time_us: u64,
    ended: bool,
    connections: Vec<Connection>,
    connected: usize,
    delivered: u64,
    divergences: u64,
    /// The first divergence, with its place in the file.
    first: Option<(usize, Divergence)>,
}

struct Shared {
    state: Mutex<State>,
    /// Changes whenever a waiting reader should look again.
    changed: watch::Sender<()>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn produce(&self, connection: usize, kind: RecordKind, payload: &[u8]) {
        self.lock().produce(connection, kind, payload);
    }
}

/// The driver's side of a replay.
pub struct Replay {
    header: RecordHeader,
    /// Whether nothing of the recording is missing.
    is_exact: bool,
    shared: Arc<Shared>,
}

impl Replay {
    /// Reads a recording made by a client. The whole file is held in memory: the outbound records
    /// ahead are needed to compare against.
    pub fn open(path: &Path) -> std::result::Result<Self, RecordError> {
        Self::load(RecordReader::open(path)?)
    }

    /// Like [`open`](Self::open), and also takes a recording that lacks something, up to where it
    /// is cut short. What it lacks shows as divergences, so this is for load, and proves nothing.
    pub fn open_inexact(path: &Path) -> std::result::Result<Self, RecordError> {
        Self::read(RecordReader::open(path)?, true)
    }

    /// Like [`open`](Self::open), from a reader. A recording that lacks anything is refused, for
    /// what it lacks would show as a divergence.
    pub fn load<R: Read>(
        reader: RecordReader<BufReader<R>>,
    ) -> std::result::Result<Self, RecordError> {
        Self::read(reader, false)
    }

    fn read<R: Read>(
        mut reader: RecordReader<BufReader<R>>,
        allows_inexact: bool,
    ) -> std::result::Result<Self, RecordError> {
        let header = reader.header().clone();
        let mut is_exact = header.flags.is_empty();
        if !is_exact && !allows_inexact {
            return Err(RecordError::Incomplete {
                flags: header.flags,
            });
        }
        if header.role != CaptureRole::Client {
            return Err(RecordError::ServerCapture);
        }
        let (mut records, mut connection) = (Vec::new(), 0);
        loop {
            let offset = reader.offset();
            let frame = match reader.next_frame() {
                Ok(Some(frame)) => frame,
                Ok(None) => break,
                Err(RecordError::Truncated { .. }) if allows_inexact => {
                    is_exact = false;
                    break;
                }
                Err(error) => return Err(error),
            };
            if frame.kind == RecordKind::Marker {
                connection = marked_connection(frame.payload).unwrap_or(connection);
                if connection >= MAX_CONNECTIONS {
                    return Err(RecordError::Invalid {
                        what: "connection number",
                        offset,
                    });
                }
                continue;
            }
            records.push(Record {
                kind: frame.kind,
                connection,
                tick: frame.tick,
                time_us: frame.time_us,
                payload: frame.payload.into(),
            });
        }
        let state = State::new(records, header.first_tick);
        let shared = Arc::new(Shared {
            state: Mutex::new(state),
            changed: watch::Sender::new(()),
        });
        Ok(Self {
            header,
            is_exact,
            shared,
        })
    }

    /// Whether the recording is complete. Only then a divergence means anything.
    pub fn is_exact(&self) -> bool {
        self.is_exact
    }

    /// The header of the recording.
    pub fn header(&self) -> &RecordHeader {
        &self.header
    }

    /// The transport to hand to the pipeline.
    pub fn transport(&self) -> ReplayTransport {
        ReplayTransport {
            shared: Arc::clone(&self.shared),
        }
    }

    /// Goes to the next clock reading or inbound record, which it releases. `None` at the end of the recording, which closes the
    /// connections once the pipeline has read what is left.
    ///
    /// The clock is the caller's: advance it by [`Step::elapsed_us`], then run the pipeline.
    pub fn step(&mut self) -> Option<Step> {
        let step = self.shared.lock().step();
        self.shared.changed.send_replace(());
        step
    }

    /// Ends the replay and compares what is left: a recorded record that the pipeline did not send
    /// is a divergence too.
    pub fn finish(self) -> ReplayOutcome {
        let mut state = self.shared.lock();
        state.ended = true;
        state.wake_streams();
        let outcome = state.outcome();
        drop(state);
        self.shared.changed.send_replace(());
        outcome
    }
}

impl State {
    fn new(records: Vec<Record>, first_tick: u32) -> Self {
        // Numbered from 0 without gaps by the recorder.
        let count = records.iter().map(|record| record.connection + 1).max();
        let mut connections: Vec<Connection> = (0..count.unwrap_or(0))
            .map(|_| Connection::default())
            .collect();
        for (index, record) in records.iter().enumerate() {
            let connection = &mut connections[record.connection as usize];
            if let Some(outbound) = connection.outbound(record.kind) {
                outbound.recorded.push_back(index);
            }
        }
        Self {
            records,
            next: 0,
            tick: first_tick,
            time_us: 0,
            ended: false,
            connections,
            connected: 0,
            delivered: 0,
            divergences: 0,
            first: None,
        }
    }

    fn step(&mut self) -> Option<Step> {
        while let Some(record) = self.records.get(self.next) {
            let index = self.next;
            self.next += 1;
            let connection = &mut self.connections[record.connection as usize];
            match record.kind {
                RecordKind::DatagramIn => connection.datagrams.push_back(index),
                RecordKind::StreamIn => connection.stream.push_message(&record.payload),
                RecordKind::Clock => {}
                _ => continue,
            }
            let step = Step {
                tick: record.tick,
                time_us: record.time_us,
                elapsed_us: record.time_us.wrapping_sub(self.time_us).cast_signed(),
                kind: record.kind,
                connection: record.connection,
            };
            (self.tick, self.time_us) = (record.tick, record.time_us);
            self.delivered += u64::from(record.kind != RecordKind::Clock);
            return Some(step);
        }
        self.ended = true;
        self.wake_streams();
        None
    }

    fn wake_streams(&mut self) {
        for connection in &mut self.connections {
            connection.stream.end();
        }
    }

    fn produce(&mut self, connection: usize, kind: RecordKind, payload: &[u8]) {
        let Some(outbound) = self.connections[connection].outbound(kind) else {
            return;
        };
        outbound.produced += 1;
        outbound.digest.add(&(payload.len() as u64).to_le_bytes());
        outbound.digest.add(payload);
        let Some(index) = outbound.recorded.pop_front() else {
            let divergence = Divergence {
                tick: self.tick,
                kind,
                offset: 0,
                recorded_len: None,
                produced_len: Some(payload.len()),
            };
            // After everything the file holds.
            return self.diverged(self.records.len(), divergence);
        };
        let recorded = &self.records[index];
        if *recorded.payload != *payload {
            let same = recorded.payload.iter().zip(payload);
            let divergence = Divergence {
                tick: recorded.tick,
                kind,
                offset: same.take_while(|(a, b)| a == b).count(),
                recorded_len: Some(recorded.payload.len()),
                produced_len: Some(payload.len()),
            };
            self.diverged(index, divergence);
        }
    }

    fn diverged(&mut self, index: usize, divergence: Divergence) {
        self.divergences += 1;
        if self.first.is_none_or(|(first, _)| index < first) {
            self.first = Some((index, divergence));
        }
    }

    fn outcome(&mut self) -> ReplayOutcome {
        let mut missing = Vec::new();
        let (mut produced, mut digest) = (0, Fnv::default());
        for connection in &mut self.connections {
            // Kinds are digested apart: how two tasks of the pipeline interleave means nothing.
            for outbound in [&mut connection.datagram_out, &mut connection.stream_out] {
                missing.extend(outbound.recorded.drain(..));
                produced += outbound.produced;
                digest.add(&outbound.digest.0.to_le_bytes());
            }
        }
        for index in missing {
            let record = &self.records[index];
            let divergence = Divergence {
                tick: record.tick,
                kind: record.kind,
                offset: 0,
                recorded_len: Some(record.payload.len()),
                produced_len: None,
            };
            self.diverged(index, divergence);
        }
        ReplayOutcome {
            delivered: self.delivered,
            produced,
            divergences: self.divergences,
            first: self.first.map(|(_, divergence)| divergence),
            output_digest: digest.0,
        }
    }
}

impl Default for Connection {
    fn default() -> Self {
        let outbound = || Outbound {
            recorded: VecDeque::new(),
            produced: 0,
            digest: Fnv::default(),
        };
        Self {
            datagrams: VecDeque::new(),
            stream: stream::Inbound::default(),
            datagram_out: outbound(),
            stream_out: outbound(),
            stream_taken: false,
            closed_locally: false,
        }
    }
}

impl Connection {
    fn outbound(&mut self, kind: RecordKind) -> Option<&mut Outbound> {
        match kind {
            RecordKind::DatagramOut => Some(&mut self.datagram_out),
            RecordKind::StreamOut => Some(&mut self.stream_out),
            _ => None,
        }
    }
}

/// FNV-1a, 64 bits: the plan's digest, stable across builds unlike `std`'s hasher.
struct Fnv(u64);

impl Default for Fnv {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Fnv {
    fn add(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

/// The transport of a replay. Each `connect` returns the next recorded connection.
#[derive(Clone)]
pub struct ReplayTransport {
    shared: Arc<Shared>,
}

impl Transport for ReplayTransport {
    type Conn = ReplayConnection;

    async fn listen(&self, _: SocketAddr) -> Result<Listener<Self::Conn>> {
        Err(NetError::Config(
            "a client recording has nothing to listen for".to_owned(),
        ))
    }

    async fn connect(&self, addr: SocketAddr, _: &[u8]) -> Result<Self::Conn> {
        let mut state = self.shared.lock();
        let index = state.connected;
        if index == state.connections.len() {
            return Err(NetError::Transport(format!(
                "the recording holds {index} connections, not one more"
            )));
        }
        state.connected += 1;
        Ok(ReplayConnection {
            shared: Arc::clone(&self.shared),
            index,
            addr,
        })
    }
}

/// One recorded connection.
#[derive(Clone)]
pub struct ReplayConnection {
    shared: Arc<Shared>,
    index: usize,
    addr: SocketAddr,
}

impl ReplayConnection {
    /// Waits until `look` finds something. It is asked again after every step.
    async fn wait<T>(&self, mut look: impl FnMut(&mut State) -> Option<T>) -> T {
        let mut changed = self.shared.changed.subscribe();
        loop {
            // Subscribed first, so a step between the look and the wait is seen.
            if let Some(found) = look(&mut self.shared.lock()) {
                return found;
            }
            // The sender is in `shared`, which `self` keeps alive.
            let _ = changed.changed().await;
        }
    }

    fn stream(&self) -> Result<Stream> {
        let connection = &mut self.shared.lock().connections[self.index];
        if std::mem::replace(&mut connection.stream_taken, true) {
            // Frames do not say which stream they were on.
            return Err(NetError::Transport(
                "a replay has one stream per connection".to_owned(),
            ));
        }
        let end = |shared: &Arc<Shared>| stream::End::new(Arc::clone(shared), self.index);
        Ok(Stream::new(
            Box::new(end(&self.shared)),
            Box::new(end(&self.shared)),
        ))
    }
}

impl ConnectionLike for ReplayConnection {
    fn max_datagram_payload(&self) -> usize {
        // No recorded payload is larger, whatever the path allowed.
        TARGET_DATAGRAM_PAYLOAD
    }

    fn send_datagram(&self, payload: &[u8]) -> Result<()> {
        let cap = self.max_datagram_payload();
        send_datagram_checked(cap, Some(cap), payload, |payload| {
            self.shared
                .produce(self.index, RecordKind::DatagramOut, payload);
            Ok(())
        })
    }

    async fn recv_datagram(&self) -> Result<Datagram> {
        self.wait(|state| {
            let connection = &mut state.connections[self.index];
            if let Some(index) = connection.datagrams.pop_front() {
                let payload = &state.records[index].payload;
                return Some(Datagram::from_slice(payload, payload.len()));
            }
            (state.ended || connection.closed_locally)
                .then(|| Err(NetError::Transport("the recording is over".to_owned())))
        })
        .await
    }

    async fn open_stream(&self) -> Result<Stream> {
        self.stream()
    }

    async fn accept_stream(&self) -> Result<Stream> {
        self.stream()
    }

    fn remote_address(&self) -> SocketAddr {
        self.addr
    }

    /// A recording does not have it.
    fn rtt(&self) -> Duration {
        Duration::ZERO
    }

    fn close_with(&self, _: u32, _: &str) {
        let connection = &mut self.shared.lock().connections[self.index];
        connection.closed_locally = true;
        connection.stream.end();
        self.shared.changed.send_replace(());
    }

    async fn closed(&self) -> Closed {
        self.wait(|state| {
            if state.connections[self.index].closed_locally {
                Some(Closed::Locally)
            } else {
                state
                    .ended
                    .then(|| Closed::Lost("the recording is over".to_owned()))
            }
        })
        .await
    }
}
