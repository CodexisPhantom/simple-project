//! The recording ring and the writer thread behind it (observability.md §7.4).

use std::fs::{self, File};
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use sixm_telemetry::metrics::{Counter, Gauge, Registry, names};
use sixm_telemetry::{Clock, MonotonicUs};

use super::format::{
    CaptureRole, FLAGS_OFFSET, FRAME_HEADER_BYTES, Flags, FrameHeader, MAX_FRAME_BYTES,
    MAX_PAYLOAD, RecordHeader, RecordKind, connection_marker,
};
use super::{RecordConfig, RecordError};

/// Frames the ring holds: over a minute of one client's traffic, 2.7 MB of memory.
pub const RING_RECORDS: usize = 4096;

const FLUSH_PERIOD: Duration = Duration::from_millis(500);
const FILE_BUFFER_BYTES: usize = 1 << 20;
/// Connection number of the empty entry that only wakes the writer.
const WAKE: u32 = u32::MAX;

/// One encoded frame and the connection it belongs to.
struct Entry {
    connection: u32,
    len: u16,
    bytes: [u8; MAX_FRAME_BYTES],
}

struct Shared {
    clock: Arc<dyn Clock>,
    started_us: i64,
    tick: AtomicU32,
    next_connection: AtomicU32,
    /// Cleared when the recording ends, for whatever reason: frames are then ignored.
    active: AtomicBool,
    written: AtomicU64,
    dropped: AtomicU64,
    bytes: AtomicU64,
    outcome: Mutex<Outcome>,
    metrics: Option<RecordMetrics>,
}

/// How the writer thread ended.
#[derive(Default)]
struct Outcome {
    flags: Flags,
    error: Option<String>,
}

impl Shared {
    fn drop_record(&self) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
        if let Some(metrics) = &self.metrics {
            metrics.dropped.add(1);
        }
    }

    /// Everything the header must admit to right now.
    fn flags(&self) -> Flags {
        let mut flags = self.outcome().flags;
        if self.dropped.load(Ordering::Relaxed) > 0 {
            flags.insert(Flags::DROPPED);
        }
        flags
    }

    fn outcome(&self) -> std::sync::MutexGuard<'_, Outcome> {
        self.outcome.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stop(&self, flag: Flags, error: Option<String>) {
        self.active.store(false, Ordering::Relaxed);
        let mut outcome = self.outcome();
        outcome.flags.insert(flag);
        outcome.error = outcome.error.take().or(error);
    }
}

/// The recorder's rows of the metric table (observability.md §5.2, §5.3).
#[derive(Clone, Copy, Debug)]
pub struct RecordMetrics {
    dropped: Counter,
    ring: Gauge,
    cap: Gauge,
}

impl RecordMetrics {
    /// Registers the metrics of the side that records.
    pub fn register(registry: &Registry, role: CaptureRole) -> sixm_telemetry::Result<Self> {
        let [dropped, ring, cap] = match role {
            CaptureRole::Client => [
                names::CLIENT_RECORD_DROPPED_TOTAL,
                names::CLIENT_RECORD_RING_RECORDS,
                names::CLIENT_RECORD_CAP_BYTES,
            ],
            CaptureRole::Server => [
                names::SERVER_RECORD_DROPPED_TOTAL,
                names::SERVER_RECORD_RING_RECORDS,
                names::SERVER_RECORD_CAP_BYTES,
            ],
        };
        Ok(Self {
            dropped: registry.counter(dropped)?,
            ring: registry.gauge(ring)?,
            cap: registry.gauge(cap)?,
        })
    }
}

/// What a finished recording holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordSummary {
    /// Frames written, connection markers included.
    pub written: u64,
    /// Frames lost to a full ring or to the payload cap.
    pub dropped: u64,
    /// Size of the file.
    pub bytes: u64,
    /// What the file header says is missing.
    pub flags: Flags,
    /// Why writing stopped, when it failed.
    pub error: Option<String>,
}

/// A recording in progress. Dropping it ends it.
pub struct Recording {
    handle: RecordHandle,
    writer: Option<JoinHandle<()>>,
}

impl Recording {
    /// Creates the file and its parent directories, writes the header and starts the writer.
    pub fn create(
        path: &Path,
        config: &RecordConfig,
        header: &RecordHeader,
        clock: Arc<dyn Clock>,
        metrics: Option<RecordMetrics>,
    ) -> Result<Self, RecordError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let sink = File::create(path)?;
        let cap = config.max_mb.saturating_mul(1_000_000);
        Self::start(sink, cap, RING_RECORDS, header, clock, metrics)
    }

    fn start(
        mut sink: impl Write + Seek + Send + 'static,
        cap_bytes: u64,
        ring_records: usize,
        header: &RecordHeader,
        clock: Arc<dyn Clock>,
        metrics: Option<RecordMetrics>,
    ) -> Result<Self, RecordError> {
        let encoded = header.encode();
        sink.write_all(&encoded)?;
        if let Some(metrics) = &metrics {
            metrics.ring.set(ring_records as i64);
            metrics
                .cap
                .set(i64::try_from(cap_bytes).unwrap_or(i64::MAX));
        }
        let shared = Arc::new(Shared {
            started_us: clock.monotonic_us().0,
            clock,
            tick: AtomicU32::new(header.first_tick),
            next_connection: AtomicU32::new(0),
            active: AtomicBool::new(true),
            written: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            bytes: AtomicU64::new(encoded.len() as u64),
            outcome: Mutex::default(),
            metrics,
        });
        let (sender, receiver) = sync_channel(ring_records);
        let writer = Writer {
            sink: BufWriter::with_capacity(FILE_BUFFER_BYTES, sink),
            shared: Arc::clone(&shared),
            cap_bytes,
            connection: None,
            flags: header.flags,
        };
        let writer = thread::Builder::new()
            .name("sixm-record".to_owned())
            .spawn(move || writer.run(&receiver))?;
        Ok(Self {
            handle: RecordHandle { sender, shared },
            writer: Some(writer),
        })
    }

    /// The side the transport and the simulation hold.
    pub fn handle(&self) -> RecordHandle {
        self.handle.clone()
    }

    /// Writes out what the ring still holds, closes the file and reports what it contains.
    /// Handles that outlive the recording record nothing more.
    pub fn finish(mut self) -> RecordSummary {
        self.shut_down();
        self.summary()
    }

    /// What the recording holds so far.
    pub fn summary(&self) -> RecordSummary {
        let shared = &self.handle.shared;
        RecordSummary {
            written: shared.written.load(Ordering::Relaxed),
            dropped: shared.dropped.load(Ordering::Relaxed),
            bytes: shared.bytes.load(Ordering::Relaxed),
            flags: shared.flags(),
            error: shared.outcome().error.clone(),
        }
    }

    fn shut_down(&mut self) {
        let Some(writer) = self.writer.take() else {
            return;
        };
        self.handle.shared.active.store(false, Ordering::Relaxed);
        // A full ring needs no wake-up: the writer looks at `active` after every frame.
        let _ = self.handle.sender.try_send(Entry {
            connection: WAKE,
            len: 0,
            bytes: [0; MAX_FRAME_BYTES],
        });
        if writer.join().is_err() {
            let error = Some("the writer thread panicked".to_owned());
            self.handle.shared.stop(Flags::STOPPED_ON_ERROR, error);
        }
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.shut_down();
    }
}

/// Feeds a [`Recording`]. Cheap to clone; no call ever waits, allocates or touches the file.
#[derive(Clone)]
pub struct RecordHandle {
    sender: SyncSender<Entry>,
    shared: Arc<Shared>,
}

impl RecordHandle {
    /// Sets the tick the next frames belong to.
    pub fn set_tick(&self, tick: u32) {
        self.shared.tick.store(tick, Ordering::Relaxed);
    }

    /// Numbers a new connection, from 0.
    pub fn connection(&self) -> ConnectionRecorder {
        ConnectionRecorder {
            connection: self.shared.next_connection.fetch_add(1, Ordering::Relaxed),
            handle: self.clone(),
        }
    }

    /// Reads the clock for the pipeline and records the reading, for a replay to give back. It
    /// belongs to the newest connection.
    pub fn sample_clock(&self) -> MonotonicUs {
        let now = self.shared.clock.monotonic_us();
        let connections = self.shared.next_connection.load(Ordering::Relaxed);
        self.push_at(now, connections.saturating_sub(1), RecordKind::Clock, &[]);
        now
    }

    fn push(&self, connection: u32, kind: RecordKind, payload: &[u8]) {
        self.push_at(self.shared.clock.monotonic_us(), connection, kind, payload);
    }

    fn push_at(&self, now: MonotonicUs, connection: u32, kind: RecordKind, payload: &[u8]) {
        let shared = &self.shared;
        if !shared.active.load(Ordering::Relaxed) {
            return;
        }
        if payload.len() > MAX_PAYLOAD {
            shared.drop_record();
            return;
        }
        let elapsed = now.0 - shared.started_us;
        let header = FrameHeader {
            kind,
            len: payload.len() as u16,
            tick: shared.tick.load(Ordering::Relaxed),
            time_us: u64::try_from(elapsed).unwrap_or(0),
        };
        let len = FRAME_HEADER_BYTES + payload.len();
        let mut entry = Entry {
            connection,
            len: len as u16,
            bytes: [0; MAX_FRAME_BYTES],
        };
        entry.bytes[..FRAME_HEADER_BYTES].copy_from_slice(&header.encode());
        entry.bytes[FRAME_HEADER_BYTES..len].copy_from_slice(payload);
        if self.sender.try_send(entry).is_err() && shared.active.load(Ordering::Relaxed) {
            shared.drop_record();
        }
    }
}

/// Records one connection.
#[derive(Clone)]
pub struct ConnectionRecorder {
    handle: RecordHandle,
    connection: u32,
}

impl ConnectionRecorder {
    /// Copies one payload into the ring. A payload over [`MAX_PAYLOAD`], or a full ring, counts
    /// as a dropped record.
    pub fn record(&self, kind: RecordKind, payload: &[u8]) {
        self.handle.push(self.connection, kind, payload);
    }
}

struct Writer<W: Write + Seek> {
    sink: BufWriter<W>,
    shared: Arc<Shared>,
    cap_bytes: u64,
    /// The connection the last frame belonged to.
    connection: Option<u32>,
    /// The flags the file header holds.
    flags: Flags,
}

impl<W: Write + Seek> Writer<W> {
    fn run(mut self, ring: &Receiver<Entry>) {
        if let Err(error) = self.drain(ring) {
            self.fail(&error);
        }
        // After a failure this is a last attempt to mark the file.
        if let Err(error) = self.sync() {
            self.fail(&error);
        }
    }

    /// Stops the recording. The first error is the one reported.
    fn fail(&self, error: &io::Error) {
        self.shared
            .stop(Flags::STOPPED_ON_ERROR, Some(error.to_string()));
    }

    /// Writes frames until the recording ends or reaches its cap.
    fn drain(&mut self, ring: &Receiver<Entry>) -> io::Result<()> {
        let mut flushed = Instant::now();
        loop {
            match ring.recv_timeout(FLUSH_PERIOD.saturating_sub(flushed.elapsed())) {
                Ok(entry) => {
                    if !self.write(&entry)? {
                        self.shared.stop(Flags::TRUNCATED, None);
                        return Ok(());
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
            if !self.shared.active.load(Ordering::Relaxed) {
                break;
            }
            if flushed.elapsed() >= FLUSH_PERIOD {
                self.sync()?;
                flushed = Instant::now();
            }
        }
        while let Ok(entry) = ring.try_recv() {
            if !self.write(&entry)? {
                self.shared.stop(Flags::TRUNCATED, None);
                break;
            }
        }
        Ok(())
    }

    /// Appends one frame, behind a marker when the connection changes. `false`: over the cap.
    fn write(&mut self, entry: &Entry) -> io::Result<bool> {
        if entry.connection == WAKE {
            return Ok(true);
        }
        let frame = &entry.bytes[..usize::from(entry.len)];
        let mut marker = [0u8; FRAME_HEADER_BYTES + 5];
        let mut prefix: &[u8] = &[];
        if self.connection != Some(entry.connection) {
            marker[..FRAME_HEADER_BYTES].copy_from_slice(&frame[..FRAME_HEADER_BYTES]);
            // Same tick and time as the frame it announces.
            marker[0] = RecordKind::Marker as u8;
            marker[2..4].copy_from_slice(&5u16.to_le_bytes());
            marker[FRAME_HEADER_BYTES..].copy_from_slice(&connection_marker(entry.connection));
            prefix = &marker;
        }
        let bytes = self.shared.bytes.load(Ordering::Relaxed) + (prefix.len() + frame.len()) as u64;
        if bytes > self.cap_bytes {
            return Ok(false);
        }
        self.sink.write_all(prefix)?;
        self.sink.write_all(frame)?;
        self.connection = Some(entry.connection);
        self.shared.bytes.store(bytes, Ordering::Relaxed);
        let frames = 1 + u64::from(!prefix.is_empty());
        self.shared.written.fetch_add(frames, Ordering::Relaxed);
        Ok(true)
    }

    /// Flushes, and brings the header flags up to date so that even a killed process leaves a
    /// file that admits what it lost.
    fn sync(&mut self) -> io::Result<()> {
        let flags = self.shared.flags();
        if flags != self.flags {
            self.sink.seek(SeekFrom::Start(FLAGS_OFFSET))?;
            self.sink.write_all(&flags.to_bytes())?;
            self.sink.seek(SeekFrom::End(0))?;
            self.flags = flags;
        }
        self.sink.flush()
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, Cursor, Seek, SeekFrom, Write};
    use std::sync::mpsc::{Receiver, channel};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use sixm_telemetry::metrics::{Registry, Sample, names};
    use sixm_telemetry::{Clock, VirtualClock};

    use super::super::format::{HEADER_BYTES, connection_marker};
    use super::super::{
        CaptureRole, Flags, MAX_PAYLOAD, RecordError, RecordHeader, RecordKind, RecordReader,
    };
    use super::{RecordMetrics, Recording};

    /// A file in memory whose writes can wait for a permit, or fail past a size.
    #[derive(Clone, Default)]
    struct Memory(Arc<Mutex<Cursor<Vec<u8>>>>);

    struct Sink {
        memory: Memory,
        gate: Option<Receiver<()>>,
        fail_past: usize,
    }

    impl Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let mut file = self.memory.0.lock().expect("memory");
            if file.position() > 0 {
                if let Some(gate) = self.gate.take() {
                    drop(file);
                    let _ = gate.recv();
                    file = self.memory.0.lock().expect("memory");
                }
                if file.position() as usize + bytes.len() > self.fail_past {
                    return Err(io::Error::other("disk full"));
                }
            }
            file.write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Seek for Sink {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.memory.0.lock().expect("memory").seek(to)
        }
    }

    impl Memory {
        fn sink(&self) -> Sink {
            Sink {
                memory: self.clone(),
                gate: None,
                fail_past: usize::MAX,
            }
        }

        fn bytes(&self) -> Vec<u8> {
            self.0.lock().expect("memory").get_ref().clone()
        }

        fn frames(&self) -> Vec<(RecordKind, u32, u64, Vec<u8>)> {
            let bytes = self.bytes();
            let mut reader = RecordReader::new(bytes.as_slice()).expect("valid header");
            let mut frames = Vec::new();
            while let Some(frame) = reader.next_frame().expect("valid frame") {
                frames.push((
                    frame.kind,
                    frame.tick,
                    frame.time_us,
                    frame.payload.to_vec(),
                ));
            }
            frames
        }

        fn flags(&self) -> Flags {
            let bytes = self.bytes();
            let reader = RecordReader::new(bytes.as_slice()).expect("valid header");
            reader.header().flags
        }
    }

    fn start(sink: Sink, cap: u64, ring: usize, clock: &Arc<VirtualClock>) -> Recording {
        let header = RecordHeader::new(CaptureRole::Client, "test");
        Recording::start(sink, cap, ring, &header, Arc::clone(clock) as _, None).expect("start")
    }

    fn clock() -> Arc<VirtualClock> {
        Arc::new(VirtualClock::new(1_000, 0))
    }

    #[test]
    fn frames_come_back_with_their_tick_time_and_connection() {
        let (memory, clock) = (Memory::default(), clock());
        let recording = start(memory.sink(), u64::MAX, 64, &clock);
        let handle = recording.handle();
        let (first, second) = (handle.connection(), handle.connection());
        first.record(RecordKind::StreamOut, b"hello");
        handle.set_tick(9);
        clock.advance(250);
        first.record(RecordKind::DatagramIn, &[7; MAX_PAYLOAD]);
        second.record(RecordKind::DatagramOut, &[]);
        clock.advance(10);
        assert_eq!(handle.sample_clock(), clock.monotonic_us());

        let summary = recording.finish();
        assert_eq!((summary.written, summary.dropped), (6, 0));
        assert!(summary.flags.is_empty());
        assert_eq!(summary.bytes, memory.bytes().len() as u64);
        let mark = |connection| connection_marker(connection).to_vec();
        assert_eq!(
            memory.frames(),
            [
                (RecordKind::Marker, 0, 0, mark(0)),
                (RecordKind::StreamOut, 0, 0, b"hello".to_vec()),
                (RecordKind::DatagramIn, 9, 250, vec![7; MAX_PAYLOAD]),
                (RecordKind::Marker, 9, 250, mark(1)),
                (RecordKind::DatagramOut, 9, 250, Vec::new()),
                (RecordKind::Clock, 9, 260, Vec::new()),
            ]
        );

        first.record(RecordKind::Clock, b"late");
        assert_eq!(handle.shared.dropped.load(super::Ordering::Relaxed), 0);
    }

    #[test]
    fn a_payload_over_the_cap_never_reaches_the_ring() {
        let (memory, clock) = (Memory::default(), clock());
        let recording = start(memory.sink(), u64::MAX, 64, &clock);
        let connection = recording.handle().connection();
        connection.record(RecordKind::DatagramIn, &[1; MAX_PAYLOAD + 1]);
        let summary = recording.finish();
        assert_eq!((summary.written, summary.dropped), (0, 1));
        assert_eq!(memory.bytes().len(), HEADER_BYTES);
        assert_eq!(memory.flags(), Flags::DROPPED);
    }

    #[test]
    fn a_stalled_disk_costs_records_and_never_time() {
        let (memory, clock) = (Memory::default(), clock());
        let (open, gate) = channel();
        let sink = Sink {
            gate: Some(gate),
            ..memory.sink()
        };
        let registry = Registry::new();
        let metrics = RecordMetrics::register(&registry, CaptureRole::Client).expect("register");
        let header = RecordHeader::new(CaptureRole::Client, "test");
        let recording =
            Recording::start(sink, 5_000_000, 8, &header, clock, Some(metrics)).expect("start");
        let connection = recording.handle().connection();

        // Larger than the file buffer, so the writer does hit the closed gate.
        let started = Instant::now();
        for _ in 0..4_000 {
            connection.record(RecordKind::DatagramIn, &[3; MAX_PAYLOAD]);
        }
        assert!(started.elapsed().as_millis() < 1_000, "the caller waited");
        let dropped = recording.summary().dropped;
        assert!(dropped > 0);

        let mut samples = Vec::new();
        registry.snapshot(&mut samples);
        let gauge = |name, value| Sample::Gauge { name, value };
        assert_eq!(
            samples,
            [
                Sample::Counter {
                    name: names::CLIENT_RECORD_DROPPED_TOTAL,
                    value: dropped,
                },
                gauge(names::CLIENT_RECORD_RING_RECORDS, 8),
                gauge(names::CLIENT_RECORD_CAP_BYTES, 5_000_000),
            ]
        );

        drop(open);
        let summary = recording.finish();
        assert_eq!(summary.flags, Flags::DROPPED);
        assert_eq!(memory.flags(), Flags::DROPPED);
        assert_eq!(memory.frames().len() as u64, summary.written);
        assert_eq!(summary.written - 1 + summary.dropped, 4_000);
    }

    #[test]
    fn the_cap_leaves_a_valid_prefix() {
        let (memory, clock) = (Memory::default(), clock());
        // Room for the marker and two frames of 116 bytes, not three.
        let cap = HEADER_BYTES as u64 + 21 + 2 * 116 + 100;
        let recording = start(memory.sink(), cap, 64, &clock);
        let connection = recording.handle().connection();
        for _ in 0..3 {
            connection.record(RecordKind::DatagramIn, &[5; 100]);
        }
        let summary = recording.finish();
        assert_eq!(summary.flags, Flags::TRUNCATED);
        assert_eq!(memory.flags(), Flags::TRUNCATED);
        assert_eq!(memory.frames().len(), 3);
        assert!(summary.bytes <= cap);
    }

    #[test]
    fn a_write_error_stops_the_recording_and_is_reported() {
        let (memory, clock) = (Memory::default(), clock());
        let sink = Sink {
            fail_past: 200,
            ..memory.sink()
        };
        let recording = start(sink, u64::MAX, 64, &clock);
        let connection = recording.handle().connection();
        connection.record(RecordKind::DatagramIn, &[5; 600]);
        let summary = recording.finish();
        assert!(summary.flags.contains(Flags::STOPPED_ON_ERROR));
        assert_eq!(summary.error.as_deref(), Some("disk full"));
    }

    #[test]
    fn a_frame_cut_short_names_its_offset() {
        let (memory, clock) = (Memory::default(), clock());
        let recording = start(memory.sink(), u64::MAX, 64, &clock);
        recording
            .handle()
            .connection()
            .record(RecordKind::Clock, &[1; 10]);
        recording.finish();
        let mut bytes = memory.bytes();
        bytes.pop();
        let mut reader = RecordReader::new(bytes.as_slice()).expect("header");
        reader.next_frame().expect("the marker is whole");
        let error = reader.next_frame().expect_err("cut");
        assert!(
            matches!(error, RecordError::Truncated { offset: 149 }),
            "{error}"
        );
    }
}
