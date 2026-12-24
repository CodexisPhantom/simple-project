//! The hand-written metrics registry of observability.md §5.1 and its snapshot.
//!
//! A metric is registered once at startup and returned as a `Copy` handle that
//! wraps a leaked atomic cell. Recording on a hot path is one relaxed atomic
//! operation (plus a linear scan of the bounds for a histogram): no allocation,
//! no lock and no dependency. A snapshot copies the current values into
//! [`Sample`] values in a stable order; [`export`] renders them as the metrics
//! log line, the console table and one JSON line.

use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

pub mod export;
pub mod registry;
pub mod sampler;
pub mod steps;
mod window;

pub use registry::{METRIC_TABLE, MetricKind, MetricSpec, MetricsReader, Registry, names};
pub use window::Window;

/// Number of atomic bucket slots in a [`Histogram`] (observability.md §5.1).
///
/// The last slot is always the overflow bucket; the remaining unused slots are
/// padding, which is why the raw array is never part of the public API.
const BUCKET_SLOTS: usize = 16;

/// Per-frame cost bounds in µs: the set of observability.md §5.1, with the
/// implicit `+Inf` overflow bucket after the last finite bound.
pub const PER_FRAME_BOUNDS_US: &[u64] = &[50, 100, 250, 500, 750, 1000, 1500, 2000, 5000];

/// Per-tick cost bounds in µs: the set of observability.md §5.1, with the
/// implicit `+Inf` overflow bucket after the last finite bound. The 16 600 µs
/// entry is the B5 budget inside the set.
pub const PER_TICK_BOUNDS_US: &[u64] = &[1000, 2000, 5000, 10_000, 15_000, 16_600, 25_000, 33_333];

/// Bounds in µs for the tick of the server and its scripts: finer than [`PER_TICK_BOUNDS_US`], so
/// that a load test sees a p99 move long before the budget. B5 is one of them.
pub const SERVER_TICK_BOUNDS_US: &[u64] = &[
    100, 250, 500, 1000, 2000, 3000, 4000, 5000, 7500, 10_000, 12_500, 15_000, 16_600, 25_000,
    33_333,
];

/// Bounds in B/s for what one client is sent. The budget of networking.md §10.3 is one of them.
pub const BYTES_PER_S_BOUNDS: &[u64] = &[
    1000, 2000, 4000, 6000, 8000, 10_000, 12_000, 14_000, 16_000, 18_000, 20_000, 20_480, 24_000,
    32_000, 65_536,
];

/// Bounds in µs for a request to the services. Their own limits are in there: 50 ms for the p99 of a
/// heartbeat, and 100 ms for a page of the browser.
pub const PER_REQUEST_BOUNDS_US: &[u64] = &[
    1000, 2500, 5000, 10_000, 25_000, 50_000, 100_000, 250_000, 1_000_000,
];

/// Bounds in µs for one step of a tick: a server with few players spends some 10 µs in one, and a
/// full one some ms.
pub const PER_STEP_BOUNDS_US: &[u64] = &[
    5, 10, 25, 50, 100, 250, 500, 1000, 2000, 5000, 10_000, 16_600,
];

/// A monotonic counter handle (`AtomicU64`), cheap to copy and safe to store
/// on the game thread.
#[derive(Clone, Copy, Debug)]
pub struct Counter {
    cell: &'static AtomicU64,
}

impl Counter {
    /// Add `n` to the counter. Relaxed: counters have no ordering contract
    /// beyond their own value.
    pub fn add(&self, n: u64) {
        self.cell.fetch_add(n, Ordering::Relaxed);
    }

    /// The current value.
    pub fn get(&self) -> u64 {
        self.cell.load(Ordering::Relaxed)
    }
}

/// A signed gauge handle (`AtomicI64`) for values that can go negative, such as
/// a delta or a sampled bandwidth.
#[derive(Clone, Copy, Debug)]
pub struct Gauge {
    cell: &'static AtomicI64,
}

impl Gauge {
    /// Set the gauge to `value`.
    pub fn set(&self, value: i64) {
        self.cell.store(value, Ordering::Relaxed);
    }

    /// Add `delta` (which may be negative) to the gauge.
    pub fn add(&self, delta: i64) {
        self.cell.fetch_add(delta, Ordering::Relaxed);
    }

    /// The current value.
    pub fn get(&self) -> i64 {
        self.cell.load(Ordering::Relaxed)
    }
}

#[derive(Debug)]
struct HistogramInner {
    bounds: &'static [u64],
    buckets: [AtomicU64; BUCKET_SLOTS],
    sum: AtomicU64,
    count: AtomicU64,
    max: AtomicU64,
}

/// A fixed-bucket histogram handle, cheap to copy and safe to store on the game
/// thread.
#[derive(Clone, Copy, Debug)]
pub struct Histogram {
    inner: &'static HistogramInner,
}

impl Histogram {
    /// Record `value` in the first bucket whose upper bound is `>= value`, or
    /// in the overflow bucket when it exceeds every finite bound.
    pub fn record(&self, value: u64) {
        let index = bucket_index(self.inner.bounds, value);
        self.inner.buckets[index].fetch_add(1, Ordering::Relaxed);
        self.inner.count.fetch_add(1, Ordering::Relaxed);
        self.inner.sum.fetch_add(value, Ordering::Relaxed);
        self.inner.max.fetch_max(value, Ordering::Relaxed);
    }

    /// The `q`-quantile (`0.0..=1.0`) of the recorded values: the upper bound
    /// of the bucket holding the nearest-rank sample, or the observed maximum
    /// when that sample falls in the overflow bucket. Returns 0 when empty.
    pub fn percentile(&self, q: f64) -> u64 {
        self.snapshot().percentile(q)
    }

    /// The current total number of recorded values.
    pub fn count(&self) -> u64 {
        self.inner.count.load(Ordering::Relaxed)
    }

    fn snapshot(&self) -> HistogramSnapshot {
        let mut buckets = [0_u64; BUCKET_SLOTS];
        let used = self.inner.bounds.len() + 1;
        for (slot, bucket) in buckets.iter_mut().take(used).enumerate() {
            *bucket = self.inner.buckets[slot].load(Ordering::Relaxed);
        }
        HistogramSnapshot {
            bounds: self.inner.bounds,
            buckets,
            sum: self.inner.sum.load(Ordering::Relaxed),
            count: self.inner.count.load(Ordering::Relaxed),
            max: self.inner.max.load(Ordering::Relaxed),
        }
    }
}

/// An immutable copy of a histogram's state at snapshot time.
///
/// The bucket array stays private because it has padding slots; use
/// [`HistogramSnapshot::bucket_counts`] for the active buckets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistogramSnapshot {
    bounds: &'static [u64],
    buckets: [u64; BUCKET_SLOTS],
    sum: u64,
    count: u64,
    max: u64,
}

impl HistogramSnapshot {
    /// One that another process counted over `bounds`: `buckets` has one more than them, for what is
    /// above the last. `None` when it has another number.
    pub fn from_parts(
        bounds: &'static [u64],
        buckets: &[u64],
        sum: u64,
        count: u64,
        max: u64,
    ) -> Option<Self> {
        if buckets.len() != bounds.len() + 1 || buckets.len() > BUCKET_SLOTS {
            return None;
        }
        let mut all = [0; BUCKET_SLOTS];
        all[..buckets.len()].copy_from_slice(buckets);
        Some(Self {
            bounds,
            buckets: all,
            sum,
            count,
            max,
        })
    }

    /// The finite bucket upper bounds; the overflow bucket follows them.
    pub fn bounds(&self) -> &'static [u64] {
        self.bounds
    }

    /// Counts of the active buckets (`bounds().len()` finite buckets plus the
    /// overflow bucket).
    pub fn bucket_counts(&self) -> &[u64] {
        &self.buckets[..self.bounds.len() + 1]
    }

    /// The sum of all recorded values.
    pub fn sum(&self) -> u64 {
        self.sum
    }

    /// The number of recorded values.
    pub fn count(&self) -> u64 {
        self.count
    }

    /// The largest recorded value, or 0 when empty.
    pub fn max(&self) -> u64 {
        self.max
    }

    /// What was recorded since `earlier`, an older snapshot of the same histogram. If the largest value
    /// of all time is older, the maximum is only known to be in the last bucket that was hit, and its
    /// bound is given.
    #[must_use]
    pub fn since(&self, earlier: &Self) -> Self {
        let buckets: [u64; BUCKET_SLOTS] =
            std::array::from_fn(|slot| self.buckets[slot].saturating_sub(earlier.buckets[slot]));
        let max = if self.max > earlier.max {
            self.max
        } else {
            let last = buckets.iter().rposition(|&count| count > 0);
            last.map_or(0, |slot| {
                self.bounds
                    .get(slot)
                    .map_or(self.max, |&bound| bound.min(self.max))
            })
        };
        Self {
            bounds: self.bounds,
            buckets,
            sum: self.sum.saturating_sub(earlier.sum),
            count: self.count.saturating_sub(earlier.count),
            max,
        }
    }

    /// The `q`-quantile (`0.0..=1.0`), computed from the snapshot's buckets.
    pub fn percentile(&self, q: f64) -> u64 {
        percentile_from_buckets(self.bounds, &self.buckets, self.count, self.max, q)
    }
}

/// One metric's value in a snapshot, in stable registry order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sample {
    /// A counter sample.
    Counter {
        /// The registered metric name.
        name: &'static str,
        /// The counter value at snapshot time.
        value: u64,
    },
    /// A gauge sample.
    Gauge {
        /// The registered metric name.
        name: &'static str,
        /// The gauge value at snapshot time.
        value: i64,
    },
    /// A histogram sample.
    Histogram {
        /// The registered metric name.
        name: &'static str,
        /// The copied histogram state.
        histogram: HistogramSnapshot,
    },
}

impl Sample {
    /// The registered metric name.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Counter { name, .. }
            | Self::Gauge { name, .. }
            | Self::Histogram { name, .. } => name,
        }
    }

    /// The kind of metric this sample came from.
    pub fn kind(&self) -> MetricKind {
        match self {
            Self::Counter { .. } => MetricKind::Counter,
            Self::Gauge { .. } => MetricKind::Gauge,
            Self::Histogram { .. } => MetricKind::Histogram,
        }
    }
}

fn bucket_index(bounds: &[u64], value: u64) -> usize {
    let mut index = 0;
    while index < bounds.len() && value > bounds[index] {
        index += 1;
    }
    index
}

fn percentile_from_buckets(
    bounds: &[u64],
    buckets: &[u64; BUCKET_SLOTS],
    count: u64,
    max: u64,
    q: f64,
) -> u64 {
    if count == 0 || q.is_nan() || q <= 0.0 {
        return 0;
    }
    let q = if q >= 1.0 { 1.0 } else { q };
    let rank = ((q * count as f64).ceil() as u64).max(1);
    let mut cumulative = 0_u64;
    for (index, bound) in bounds.iter().enumerate() {
        cumulative = cumulative.saturating_add(buckets[index]);
        if cumulative >= rank {
            return *bound;
        }
    }
    max
}

#[cfg(test)]
mod tests {
    use super::registry::{METRIC_TABLE, names};
    use super::{PER_FRAME_BOUNDS_US, PER_TICK_BOUNDS_US, Registry, Sample};
    use crate::error::Error;

    #[test]
    fn percentile_from_known_buckets() {
        let registry = Registry::new();
        let histogram = registry
            .histogram("sixm_test_percentile_us", PER_FRAME_BOUNDS_US)
            .expect("register histogram");
        for value in [10, 75, 200, 1200, 9000] {
            histogram.record(value);
        }

        // Five values: bucket <=50 has 1, <=250 has 3, <=1500 has 4,
        // overflow has 1.
        assert_eq!(histogram.percentile(0.20), 50);
        assert_eq!(histogram.percentile(0.50), 250);
        assert_eq!(histogram.percentile(0.80), 1500);
        assert_eq!(histogram.percentile(0.95), 9000);
        assert_eq!(histogram.percentile(0.99), 9000);
        assert_eq!(histogram.count(), 5);

        let mut samples = Vec::new();
        registry.snapshot(&mut samples);
        let sample = samples
            .iter()
            .find(|sample| sample.name() == "sixm_test_percentile_us")
            .expect("histogram sample");
        let Sample::Histogram { histogram, .. } = sample else {
            panic!("expected histogram sample");
        };
        assert_eq!(histogram.sum(), 10_485);
        assert_eq!(histogram.max(), 9000);
        assert_eq!(
            histogram.bucket_counts().len(),
            PER_FRAME_BOUNDS_US.len() + 1
        );
    }

    #[test]
    fn snapshot_names_are_stable() {
        let registry = Registry::new();
        for spec in METRIC_TABLE.iter().rev() {
            match spec.kind {
                super::MetricKind::Counter => {
                    registry.counter(spec.name).expect("register counter");
                }
                super::MetricKind::Gauge => {
                    registry.gauge(spec.name).expect("register gauge");
                }
                super::MetricKind::Histogram => {
                    registry
                        .histogram(spec.name, spec.bounds.unwrap_or(PER_FRAME_BOUNDS_US))
                        .expect("register histogram");
                }
            }
        }

        let mut samples = Vec::new();
        registry.snapshot(&mut samples);
        let actual: Vec<&str> = samples.iter().map(Sample::name).collect();
        let expected: Vec<&str> = METRIC_TABLE.iter().map(|spec| spec.name).collect();
        assert_eq!(actual, expected);

        // A metric name is an API: renaming one breaks dashboards (P6 row 2).
        assert_eq!(names::CLIENT_FRAME_COST_US, "sixm_client_frame_cost_us");
        assert_eq!(names::CLIENT_TICK_COST_US, "sixm_client_tick_cost_us");
        assert_eq!(names::CLIENT_CARRIER_COST_NS, "sixm_client_carrier_cost_ns");
        assert_eq!(names::CLIENT_PRESENT_COST_US, "sixm_client_present_cost_us");
        assert_eq!(names::CLIENT_LOG_COST_NS, "sixm_client_log_cost_ns");
        assert_eq!(
            names::CLIENT_LOG_LINES_DROPPED_TOTAL,
            "sixm_client_log_lines_dropped_total"
        );
        assert_eq!(
            names::CLIENT_LOG_WRITE_ERRORS_TOTAL,
            "sixm_client_log_write_errors_total"
        );
        assert_eq!(names::CLIENT_RAM_PRIVATE_MB, "sixm_client_ram_private_mb");
        assert_eq!(
            names::CLIENT_NET_RX_BYTES_PER_S,
            "sixm_client_net_rx_bytes_per_s"
        );
        assert_eq!(
            names::CLIENT_NET_TX_BYTES_PER_S,
            "sixm_client_net_tx_bytes_per_s"
        );
        assert_eq!(names::CLIENT_SNAPSHOT_BYTES, "sixm_client_snapshot_bytes");
        assert_eq!(names::CLIENT_ENTITIES_REMOTE, "sixm_client_entities_remote");
        assert_eq!(names::CLIENT_ENTITIES_DRAWN, "sixm_client_entities_drawn");
        assert_eq!(
            names::CLIENT_SPAWN_PINS_IN_FLIGHT,
            "sixm_client_spawn_pins_in_flight"
        );
        assert_eq!(
            names::CLIENT_SPAWN_PINS_LEAKED_TOTAL,
            "sixm_client_spawn_pins_leaked_total"
        );
        assert_eq!(
            names::CLIENT_SPAWN_LATENCY_MS,
            "sixm_client_spawn_latency_ms"
        );
        assert_eq!(names::CLIENT_SCRIPT_CPU_US, "sixm_client_script_cpu_us");
        assert_eq!(names::CLIENT_WRITE_BATCH_US, "sixm_client_write_batch_us");
        assert_eq!(
            names::CLIENT_WRITE_CALLS_TOTAL,
            "sixm_client_write_calls_total"
        );
        assert_eq!(
            names::CLIENT_POSITION_LOG_ERRORS_TOTAL,
            "sixm_client_position_log_errors_total"
        );
        assert_eq!(
            names::CLIENT_RECORD_DROPPED_TOTAL,
            "sixm_client_record_dropped_total"
        );
        assert_eq!(names::CLIENT_OVERLAY_COST_US, "sixm_client_overlay_cost_us");
        assert_eq!(names::SERVER_TICK_US, "sixm_server_tick_us");
        assert_eq!(
            names::SERVER_TICK_OVERRUNS_TOTAL,
            "sixm_server_tick_overruns_total"
        );
        assert_eq!(names::SERVER_TICK_RATE_HZ, "sixm_server_tick_rate_hz");
        assert_eq!(names::SERVER_PLAYERS, "sixm_server_players");
        assert_eq!(names::SERVER_ENTITIES, "sixm_server_entities");
        assert_eq!(
            names::SERVER_NET_RX_BYTES_PER_S,
            "sixm_server_net_rx_bytes_per_s"
        );
        assert_eq!(
            names::SERVER_NET_TX_BYTES_PER_S,
            "sixm_server_net_tx_bytes_per_s"
        );
        assert_eq!(names::SERVER_NET_QUEUE_DEPTH, "sixm_server_net_queue_depth");
        assert_eq!(names::SERVER_RAM_RSS_MB, "sixm_server_ram_rss_mb");
        assert_eq!(
            names::SERVER_SCRIPT_CPU_US_PER_TICK,
            "sixm_server_script_cpu_us_per_tick"
        );
        assert_eq!(
            names::SERVER_RECORD_DROPPED_TOTAL,
            "sixm_server_record_dropped_total"
        );
        assert_eq!(
            names::SERVER_VALIDATION_REJECTS_TOTAL,
            "sixm_server_validation_rejects_total"
        );
        assert_eq!(
            names::SERVER_ENTITY_CREATE_DENIED_TOTAL,
            "sixm_server_entity_create_denied_total"
        );
        assert_eq!(
            names::SERVER_ENTITIES_SPAWNED_TOTAL,
            "sixm_server_entities_spawned_total"
        );
        assert_eq!(
            names::SERVER_CLIENT_BUDGET_BYTES_PER_S,
            "sixm_server_client_budget_bytes_per_s"
        );
        assert_eq!(
            names::SERVER_SNAPSHOT_RECORDS_DROPPED_TOTAL,
            "sixm_server_snapshot_records_dropped_total"
        );
        assert_eq!(
            names::SERVER_SNAPSHOTS_SKIPPED_TOTAL,
            "sixm_server_snapshots_skipped_total"
        );
        assert_eq!(
            names::SERVER_DATAGRAMS_DROPPED_TOTAL,
            "sixm_server_datagrams_dropped_total"
        );
    }

    #[test]
    fn duplicate_registration_is_an_error() {
        let registry = Registry::new();
        registry
            .counter(names::CLIENT_LOG_LINES_DROPPED_TOTAL)
            .expect("first registration");
        let error = registry
            .counter(names::CLIENT_LOG_LINES_DROPPED_TOTAL)
            .expect_err("duplicate counter must fail");
        assert!(matches!(
            error,
            Error::DuplicateMetric(names::CLIENT_LOG_LINES_DROPPED_TOTAL)
        ));

        registry
            .gauge(names::CLIENT_RAM_PRIVATE_MB)
            .expect("first gauge");
        assert!(matches!(
            registry.gauge(names::CLIENT_RAM_PRIVATE_MB),
            Err(Error::DuplicateMetric(names::CLIENT_RAM_PRIVATE_MB))
        ));

        registry
            .histogram(names::SERVER_TICK_US, PER_TICK_BOUNDS_US)
            .expect("first histogram");
        assert!(matches!(
            registry.histogram(names::SERVER_TICK_US, PER_TICK_BOUNDS_US),
            Err(Error::DuplicateMetric(names::SERVER_TICK_US))
        ));

        // A name is unique across kinds as well.
        assert!(matches!(
            registry.counter(names::CLIENT_RAM_PRIVATE_MB),
            Err(Error::DuplicateMetric(names::CLIENT_RAM_PRIVATE_MB))
        ));
    }

    #[test]
    fn histogram_counts_overflow_bucket() {
        let registry = Registry::new();
        let histogram = registry
            .histogram("sixm_test_overflow_us", &[50, 100])
            .expect("register histogram");
        histogram.record(100);
        histogram.record(101);
        histogram.record(42);

        let mut samples = Vec::new();
        registry.snapshot(&mut samples);
        let sample = samples
            .iter()
            .find(|sample| sample.name() == "sixm_test_overflow_us")
            .expect("histogram sample");
        let Sample::Histogram { histogram, .. } = sample else {
            panic!("expected histogram sample");
        };
        // Buckets are <=50, <=100 and the overflow bucket.
        assert_eq!(histogram.bucket_counts(), &[1, 1, 1]);
        assert_eq!(histogram.count(), 3);
        assert_eq!(histogram.percentile(1.0), 101);
        assert_eq!(histogram.max(), 101);
    }

    #[test]
    fn gauge_tracks_signed_deltas() {
        let registry = Registry::new();
        let gauge = registry
            .gauge(names::CLIENT_NET_RX_BYTES_PER_S)
            .expect("register gauge");
        gauge.set(1_000);
        gauge.add(-250);
        assert_eq!(gauge.get(), 750);
        gauge.set(-10);
        assert_eq!(gauge.get(), -10);
    }

    #[test]
    fn registration_rejects_invalid_histogram_bounds() {
        let registry = Registry::new();
        assert!(matches!(
            registry.histogram("sixm_test_unsorted", &[100, 50]),
            Err(Error::InvalidMetricBounds("sixm_test_unsorted"))
        ));
        static TOO_MANY: [u64; 16] = [0; 16];
        assert!(matches!(
            registry.histogram("sixm_test_too_many", &TOO_MANY),
            Err(Error::InvalidMetricBounds("sixm_test_too_many"))
        ));
        // The rejected names were not registered, so they can still be used.
        assert!(registry.counter("sixm_test_unsorted").is_ok());
    }
}
