//! What a client counts of its session (observability.md §5.2): the entities of the others, and
//! what the link carries. A relaxed store or add each, so the game thread may do it.

use std::time::Duration;

use sixm_common::Tick;
use sixm_telemetry::metrics::{Counter, Gauge, Histogram, PER_FRAME_BOUNDS_US, Registry, names};
use sixm_telemetry::{MonotonicUs, Result};
use sixm_ui::PaintCounts;

/// Bounds of the snapshot sizes, in bytes. The D1 snapshot has 133, and the largest there is 938
/// (networking.md §10.2).
pub const SNAPSHOT_BOUNDS_B: &[u64] = &[25, 50, 100, 150, 200, 300, 400, 600, 800, 950, 1_200];

/// A snapshot in several datagrams repeats this header in each. It is counted once.
const HEADER_BYTES: u64 = 10;
/// How long the link is measured before its rates change.
const WINDOW_US: i64 = 1_000_000;

/// The metrics of a session, for [`ClientFrame::count_into`](crate::ClientFrame::count_into).
#[derive(Clone, Copy, Debug)]
pub struct ClientMetrics {
    entities_remote: Gauge,
    entities_drawn: Gauge,
    received_per_s: Gauge,
    sent_per_s: Gauge,
    snapshot_bytes: Histogram,
    log_errors: Counter,
    script_cpu: Histogram,
    write_batch: Histogram,
    write_calls: Counter,
    paints: Counter,
    paints_dropped: Counter,
}

impl ClientMetrics {
    /// Registers them. A process does it once, and its sessions share them.
    pub fn register(registry: &Registry) -> Result<Self> {
        Ok(Self {
            entities_remote: registry.gauge(names::CLIENT_ENTITIES_REMOTE)?,
            entities_drawn: registry.gauge(names::CLIENT_ENTITIES_DRAWN)?,
            received_per_s: registry.gauge(names::CLIENT_NET_RX_BYTES_PER_S)?,
            sent_per_s: registry.gauge(names::CLIENT_NET_TX_BYTES_PER_S)?,
            snapshot_bytes: registry.histogram(names::CLIENT_SNAPSHOT_BYTES, SNAPSHOT_BOUNDS_B)?,
            log_errors: registry.counter(names::CLIENT_POSITION_LOG_ERRORS_TOTAL)?,
            script_cpu: registry.histogram(names::CLIENT_SCRIPT_CPU_US, PER_FRAME_BOUNDS_US)?,
            write_batch: registry.histogram(names::CLIENT_WRITE_BATCH_US, PER_FRAME_BOUNDS_US)?,
            write_calls: registry.counter(names::CLIENT_WRITE_CALLS_TOTAL)?,
            paints: registry.counter(names::CLIENT_UI_PAINTS_TOTAL)?,
            paints_dropped: registry.counter(names::CLIENT_UI_PAINTS_DROPPED_TOTAL)?,
        })
    }

    /// Counts what all scripts used in a frame.
    pub(crate) fn script_cpu(&self, took: Duration) {
        let took = u64::try_from(took.as_micros()).unwrap_or(u64::MAX);
        self.script_cpu.record(took);
    }

    /// Counts what the browser painted in a frame.
    pub(crate) fn painted(&self, painted: PaintCounts) {
        self.paints.add(painted.paints);
        self.paints_dropped.add(painted.dropped);
    }
}

/// Counts one session into the metrics.
#[derive(Debug)]
pub(crate) struct Meter {
    metrics: ClientMetrics,
    window: Option<MonotonicUs>,
    received: u64,
    sent: u64,
    /// The snapshot whose datagrams arrive, and its size until now.
    snapshot: Option<(Tick, u64)>,
    log_errors: u64,
}

impl Meter {
    pub fn new(metrics: ClientMetrics) -> Self {
        Self {
            metrics,
            window: None,
            received: 0,
            sent: 0,
            snapshot: None,
            log_errors: 0,
        }
    }

    pub fn received(&mut self, bytes: usize) {
        self.received += bytes as u64;
    }

    pub fn sent(&mut self, bytes: usize) {
        self.sent += bytes as u64;
    }

    /// The calls of one frame that showed the entities of the others, and what they took together.
    pub fn written(&self, calls: usize, took_us: u32) {
        self.metrics.write_calls.add(calls as u64);
        self.metrics.write_batch.record(u64::from(took_us));
    }

    /// A datagram of the snapshot of `tick`. The size of a snapshot is known when the next one
    /// begins: no datagram says how many there are.
    pub fn snapshot(&mut self, tick: Tick, bytes: usize) {
        let bytes = bytes as u64;
        match &mut self.snapshot {
            Some((of, size)) if *of == tick => *size += bytes.saturating_sub(HEADER_BYTES),
            last => {
                if let Some((_, size)) = last.replace((tick, bytes)) {
                    self.metrics.snapshot_bytes.record(size);
                }
            }
        }
    }

    /// Ends a frame, in which `remote` entities were known and `drawn` of them in the game.
    /// `log_errors` is how many writes of the position logs failed until now.
    pub fn frame(&mut self, now: MonotonicUs, remote: usize, drawn: usize, log_errors: u64) {
        let count = |count: usize| i64::try_from(count).unwrap_or(i64::MAX);
        self.metrics.entities_remote.set(count(remote));
        self.metrics.entities_drawn.set(count(drawn));
        self.metrics
            .log_errors
            .add(log_errors.saturating_sub(self.log_errors));
        self.log_errors = log_errors;

        let since = *self.window.get_or_insert(now);
        let elapsed = now.0 - since.0;
        if elapsed < WINDOW_US {
            return;
        }
        let per_second = |bytes: u64| {
            let rate = u128::from(bytes) * 1_000_000 / elapsed.unsigned_abs() as u128;
            i64::try_from(rate).unwrap_or(i64::MAX)
        };
        self.metrics.received_per_s.set(per_second(self.received));
        self.metrics.sent_per_s.set(per_second(self.sent));
        (self.received, self.sent, self.window) = (0, 0, Some(now));
    }
}
