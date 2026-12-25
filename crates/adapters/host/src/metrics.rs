//! `QueryPerformanceCounter` bracket around the present composite and the
//! per-second window report (observability.md §5.2, performance.md B2).
//!
//! The present path records one sample per composite it drew; the window
//! rolls over once per second and logs p50/p99/max together with the present,
//! dirty-rect and composite counters. All hot-path updates are relaxed
//! atomics: no allocation and no blocking call runs in `Present`.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};

use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

/// Bucket upper bounds in microseconds; the last slot is the overflow bucket.
pub(crate) const COMPOSITE_BUCKETS_US: &[u64] = &[5, 10, 20, 30, 40, 50, 75, 100, 250, 1_000];
/// Fixed atomic bucket slots (bounds plus overflow).
const BUCKET_SLOTS: usize = 16;
/// Sentinel for a window whose first sample has not arrived yet.
const UNSTARTED: i64 = i64::MIN;

/// The B2 budget the spike is testing, in microseconds per present.
pub(crate) const B2_BUDGET_US: u64 = 50;

/// A fixed-bucket histogram with a one-second window and window counters.
pub(crate) struct PresentWindow {
    buckets: [AtomicU64; BUCKET_SLOTS],
    count: AtomicU64,
    sum: AtomicU64,
    max: AtomicU64,
    start_qpc: AtomicI64,
    flushing: AtomicBool,
    present_calls: AtomicU64,
    composite_runs: AtomicU64,
    composite_failures: AtomicU64,
    composite_skips: AtomicU64,
    texture_refusals: AtomicU64,
    present1_calls: AtomicU64,
    present1_dirty_nonempty: AtomicU64,
    dirty_rects: AtomicU64,
}

impl PresentWindow {
    pub(crate) const fn new() -> Self {
        Self {
            buckets: [const { AtomicU64::new(0) }; BUCKET_SLOTS],
            count: AtomicU64::new(0),
            sum: AtomicU64::new(0),
            max: AtomicU64::new(0),
            start_qpc: AtomicI64::new(UNSTARTED),
            flushing: AtomicBool::new(false),
            present_calls: AtomicU64::new(0),
            composite_runs: AtomicU64::new(0),
            composite_failures: AtomicU64::new(0),
            composite_skips: AtomicU64::new(0),
            texture_refusals: AtomicU64::new(0),
            present1_calls: AtomicU64::new(0),
            present1_dirty_nonempty: AtomicU64::new(0),
            dirty_rects: AtomicU64::new(0),
        }
    }

    /// Record one composite cost sample in microseconds at `now_qpc` ticks.
    pub(crate) fn record_us(&self, value_us: u64, now_qpc: i64) {
        self.start_window(now_qpc);
        let index = bucket_index(COMPOSITE_BUCKETS_US, value_us);
        self.buckets[index].fetch_add(1, Ordering::Relaxed);
        self.count.fetch_add(1, Ordering::Relaxed);
        self.sum.fetch_add(value_us, Ordering::Relaxed);
        self.max.fetch_max(value_us, Ordering::Relaxed);
    }

    fn start_window(&self, now_qpc: i64) {
        let _ = self.start_qpc.compare_exchange(
            UNSTARTED,
            now_qpc,
            Ordering::AcqRel,
            Ordering::Relaxed,
        );
    }

    /// Flush and reset the window when at least `freq` ticks have elapsed
    /// since its start. Concurrent callers: one wins the flush, others return
    /// `None`; samples racing the reset may be dropped, never double counted.
    pub(crate) fn flush_if_due(&self, now_qpc: i64, freq: i64) -> Option<WindowSummary> {
        let start = self.start_qpc.load(Ordering::Acquire);
        if start == UNSTARTED || freq <= 0 || now_qpc.saturating_sub(start) < freq {
            return None;
        }
        if self.flushing.swap(true, Ordering::AcqRel) {
            return None;
        }
        let start = self.start_qpc.load(Ordering::Acquire);
        if start == UNSTARTED || now_qpc.saturating_sub(start) < freq {
            self.flushing.store(false, Ordering::Release);
            return None;
        }
        let mut snapshot = [0_u64; BUCKET_SLOTS];
        for (slot, bucket) in snapshot
            .iter_mut()
            .take(COMPOSITE_BUCKETS_US.len() + 1)
            .enumerate()
        {
            *bucket = self.buckets[slot].swap(0, Ordering::Relaxed);
        }
        let count = self.count.swap(0, Ordering::Relaxed);
        let max = self.max.swap(0, Ordering::Relaxed);
        let summary = WindowSummary {
            composite_count: count,
            composite_sum_us: self.sum.swap(0, Ordering::Relaxed),
            composite_p50_us: percentile_from_buckets(
                COMPOSITE_BUCKETS_US,
                &snapshot,
                count,
                max,
                0.50,
            ),
            composite_p99_us: percentile_from_buckets(
                COMPOSITE_BUCKETS_US,
                &snapshot,
                count,
                max,
                0.99,
            ),
            composite_max_us: max,
            present_calls: self.present_calls.swap(0, Ordering::Relaxed),
            composite_runs: self.composite_runs.swap(0, Ordering::Relaxed),
            composite_failures: self.composite_failures.swap(0, Ordering::Relaxed),
            composite_skips: self.composite_skips.swap(0, Ordering::Relaxed),
            texture_refusals: self.texture_refusals.swap(0, Ordering::Relaxed),
            present1_calls: self.present1_calls.swap(0, Ordering::Relaxed),
            present1_dirty_nonempty: self.present1_dirty_nonempty.swap(0, Ordering::Relaxed),
            dirty_rects: self.dirty_rects.swap(0, Ordering::Relaxed),
        };
        self.start_qpc.store(now_qpc, Ordering::Release);
        self.flushing.store(false, Ordering::Release);
        Some(summary)
    }

    pub(crate) fn record_present_call(&self) {
        self.present_calls.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn record_composite_run(&self) {
        self.composite_runs.fetch_add(1, Ordering::Relaxed);
    }

    /// Record one composite that drew: the run counter first, then the QPC
    /// sample and rollover check, so a flush at the boundary counts both.
    pub(crate) fn record_drew(
        &self,
        start_qpc: i64,
        now_qpc: i64,
        freq: i64,
    ) -> Option<WindowSummary> {
        self.record_composite_run();
        let elapsed_us = ticks_to_us(now_qpc - start_qpc, freq);
        self.record_us(elapsed_us, now_qpc);
        self.flush_if_due(now_qpc, freq)
    }

    pub(crate) fn record_composite_failure(&self) {
        self.composite_failures.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn record_composite_skip(&self) {
        self.composite_skips.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn record_present1(&self, dirty_rect_count: u32) {
        self.present1_calls.fetch_add(1, Ordering::Relaxed);
        if dirty_rect_count > 0 {
            self.present1_dirty_nonempty.fetch_add(1, Ordering::Relaxed);
            self.dirty_rects
                .fetch_add(u64::from(dirty_rect_count), Ordering::Relaxed);
        }
    }

    #[cfg(test)]
    pub(crate) fn counters_snapshot(&self) -> WindowSummary {
        WindowSummary {
            present_calls: self.present_calls.load(Ordering::Relaxed),
            composite_runs: self.composite_runs.load(Ordering::Relaxed),
            composite_failures: self.composite_failures.load(Ordering::Relaxed),
            composite_skips: self.composite_skips.load(Ordering::Relaxed),
            texture_refusals: self.texture_refusals.load(Ordering::Relaxed),
            present1_calls: self.present1_calls.load(Ordering::Relaxed),
            present1_dirty_nonempty: self.present1_dirty_nonempty.load(Ordering::Relaxed),
            dirty_rects: self.dirty_rects.load(Ordering::Relaxed),
            ..WindowSummary::default()
        }
    }
}

/// One flushed 1 s window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WindowSummary {
    pub(crate) composite_count: u64,
    pub(crate) composite_sum_us: u64,
    pub(crate) composite_p50_us: u64,
    pub(crate) composite_p99_us: u64,
    pub(crate) composite_max_us: u64,
    pub(crate) present_calls: u64,
    pub(crate) composite_runs: u64,
    pub(crate) composite_failures: u64,
    pub(crate) composite_skips: u64,
    pub(crate) texture_refusals: u64,
    pub(crate) present1_calls: u64,
    pub(crate) present1_dirty_nonempty: u64,
    pub(crate) dirty_rects: u64,
}

impl WindowSummary {
    /// Composite runs per present in the window as a fixed-point ratio
    /// (`composite_runs * 1000 / present_calls`) so no float formatting is
    /// needed in the log line; 0 when no present was seen.
    pub(crate) fn composite_runs_per_present_permille(self) -> u64 {
        if self.present_calls == 0 {
            0
        } else {
            self.composite_runs
                .saturating_mul(1_000)
                .checked_div(self.present_calls)
                .unwrap_or(0)
        }
    }
}

static WINDOW: PresentWindow = PresentWindow::new();
static FREQ: OnceLock<i64> = OnceLock::new();
static BACKEND: OnceLock<&'static str> = OnceLock::new();

pub(crate) fn window() -> &'static PresentWindow {
    &WINDOW
}

fn bucket_index(bounds: &[u64], value: u64) -> usize {
    let mut index = 0;
    while index < bounds.len() && value > bounds[index] {
        index += 1;
    }
    index
}

/// Nearest-rank percentile over fixed bucket counts; overflow uses `max`.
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
    if q >= 1.0 {
        return max;
    }
    let target = (q * count as f64).ceil().max(1.0) as u64;
    let mut seen = 0_u64;
    for (index, &bucket) in buckets.iter().enumerate().take(bounds.len() + 1) {
        seen = seen.saturating_add(bucket);
        if seen >= target {
            return bounds.get(index).copied().unwrap_or(max);
        }
    }
    max
}

#[inline]
pub(crate) fn qpc_now() -> i64 {
    let mut counter = 0_i64;
    // SAFETY: QueryPerformanceCounter writes to the valid `i64` pointer and
    // has no other preconditions.
    unsafe {
        let _ = QueryPerformanceCounter(&mut counter);
    }
    counter
}

pub(crate) fn qpc_frequency() -> i64 {
    *FREQ.get_or_init(|| {
        let mut frequency = 0_i64;
        // SAFETY: QueryPerformanceFrequency writes to the valid `i64` pointer.
        let ok = unsafe { QueryPerformanceFrequency(&mut frequency) };
        if ok.is_ok() && frequency > 0 {
            frequency
        } else {
            10_000_000
        }
    })
}

/// Convert a QPC tick delta to microseconds without overflowing on long gaps.
pub(crate) fn ticks_to_us(ticks: i64, freq: i64) -> u64 {
    if ticks <= 0 || freq <= 0 {
        return 0;
    }
    u64::try_from((u128::from(ticks as u64) * 1_000_000) / freq as u128).unwrap_or(u64::MAX)
}

/// Start the `QueryPerformanceCounter` bracket around our draw.
pub(crate) fn start_bracket() -> i64 {
    qpc_now()
}

/// Close the bracket for a composite that drew and record the run before the
/// cost sample, so a rollover flush at the boundary sees both.
pub(crate) fn finish_composite(start_qpc: i64) {
    let now = qpc_now();
    if let Some(summary) = WINDOW.record_drew(start_qpc, now, qpc_frequency()) {
        log_window(summary);
    }
}

pub(crate) fn schedule_flush() {
    // Check the window every 16 presents instead of taking a QPC reading on
    // every present; the hidden path stays close to one atomic update.
    if WINDOW.present_calls.load(Ordering::Relaxed) & 15 == 0 {
        let now = qpc_now();
        WINDOW.start_window(now);
        maybe_flush(now);
    }
}

pub(crate) fn record_composite_failure() {
    WINDOW.record_composite_failure();
}

pub(crate) fn record_composite_skip() {
    WINDOW.record_composite_skip();
}

pub(crate) fn record_texture_refusal() {
    WINDOW.texture_refusals.fetch_add(1, Ordering::Relaxed);
}

/// Map the layer's frame-generation environment switches to the backend label in the metrics line.
///
/// XeSS takes precedence over `LARP_FG_BACKEND`: `xefg::on()` suppresses the Streamline factory
/// upgrade in both larp and larp-amd, and `xefg::swap_chain` replaces the plain swap chain.
pub(crate) fn parse_backend_label(
    fg_backend: Option<&str>,
    xess_fg: Option<&str>,
    fsr_fg_proxy: Option<&str>,
) -> &'static str {
    let xess_on = xess_fg.is_some_and(|value| {
        value
            .trim()
            .trim_end_matches(['x', 'X'])
            .parse::<u32>()
            .is_ok_and(|multiplier| (2..=6).contains(&multiplier))
    });
    if xess_on {
        return "xess-fg-proxy";
    }
    if fg_backend.is_some_and(|value| value.trim().eq_ignore_ascii_case("ngx")) {
        return "ngx";
    }
    if fg_backend.is_some_and(|value| value.trim().eq_ignore_ascii_case("streamline")) {
        return "streamline";
    }
    let fsr_on = fsr_fg_proxy.is_some_and(|value| {
        let value = value.trim();
        value.eq_ignore_ascii_case("1")
            || value.eq_ignore_ascii_case("on")
            || value.eq_ignore_ascii_case("true")
    });
    if fsr_on { "fsr-fg-proxy" } else { "off" }
}

/// Cache the active frame-generation backend label once, for the window line.
pub(crate) fn init_backend_label() {
    let fg_backend = std::env::var("LARP_FG_BACKEND").ok();
    let xess_fg = std::env::var("LARP_XESS_FG").ok();
    let fsr_fg_proxy = std::env::var("LARP_FSR_FG_PROXY").ok();
    let label = parse_backend_label(
        fg_backend.as_deref(),
        xess_fg.as_deref(),
        fsr_fg_proxy.as_deref(),
    );
    let _ = BACKEND.set(label);
}

pub(crate) fn backend_label() -> &'static str {
    BACKEND.get().copied().unwrap_or("off")
}

fn log_window(summary: WindowSummary) {
    #[cfg(feature = "dev-tools")]
    crate::present::dev_tools::present_window(&summary);
    tracing::info!(
        event = "present_metrics",
        host_profile = crate::profile::active().name,
        backend = backend_label(),
        window_ms = 1_000,
        composite_count = summary.composite_count,
        composite_p50_us = summary.composite_p50_us,
        composite_p99_us = summary.composite_p99_us,
        composite_max_us = summary.composite_max_us,
        composite_budget_us = B2_BUDGET_US,
        present_calls = summary.present_calls,
        composite_runs = summary.composite_runs,
        composite_failures = summary.composite_failures,
        composite_skips = summary.composite_skips,
        texture_refusals = summary.texture_refusals,
        composite_runs_per_present_permille = summary.composite_runs_per_present_permille(),
        present1_calls = summary.present1_calls,
        present1_dirty_nonempty = summary.present1_dirty_nonempty,
        present1_dirty_rects = summary.dirty_rects,
        "present composite window"
    );
}

fn maybe_flush(now: i64) {
    let Some(summary) = WINDOW.flush_if_due(now, qpc_frequency()) else {
        return;
    };
    log_window(summary);
}

#[cfg(test)]
mod tests {
    use super::{
        B2_BUDGET_US, COMPOSITE_BUCKETS_US, PresentWindow, WindowSummary, parse_backend_label,
        percentile_from_buckets, ticks_to_us,
    };
    use std::sync::atomic::Ordering;

    fn bucket_array(values: &[u64]) -> [u64; super::BUCKET_SLOTS] {
        let mut buckets = [0_u64; super::BUCKET_SLOTS];
        for &value in values {
            buckets[super::bucket_index(COMPOSITE_BUCKETS_US, value)] += 1;
        }
        buckets
    }

    #[test]
    fn percentiles_use_nearest_rank_and_the_budget_boundary() {
        let values = [3, 7, 12, 25, 45, 55, 500];
        let buckets = bucket_array(&values);
        assert_eq!(
            percentile_from_buckets(COMPOSITE_BUCKETS_US, &buckets, 7, 500, 0.50),
            30
        );
        assert_eq!(
            percentile_from_buckets(COMPOSITE_BUCKETS_US, &buckets, 7, 500, 0.99),
            1_000
        );
        assert!(COMPOSITE_BUCKETS_US.contains(&B2_BUDGET_US));
        assert_eq!(
            percentile_from_buckets(COMPOSITE_BUCKETS_US, &buckets, 7, 500, 1.0),
            500
        );
        assert_eq!(
            percentile_from_buckets(COMPOSITE_BUCKETS_US, &buckets, 0, 0, 0.50),
            0
        );
    }

    #[test]
    fn window_flushes_once_per_second_and_resets() {
        let window = PresentWindow::new();
        window.record_us(12, 100);
        window.record_us(48, 200);
        window.record_present_call();
        window.record_present_call();
        window.record_composite_run();
        window.record_composite_run();
        window.record_composite_run();
        window.record_composite_failure();
        window.record_composite_skip();
        window.record_present1(2);
        window.record_present1(0);
        assert!(window.flush_if_due(999, 1_000).is_none());

        let summary = window.flush_if_due(1_100, 1_000).expect("window due");
        assert_eq!(summary.composite_count, 2);
        assert_eq!(summary.composite_sum_us, 60);
        assert_eq!(summary.composite_max_us, 48);
        assert_eq!(summary.composite_p50_us, 20);
        assert_eq!(summary.composite_p99_us, 50);
        assert_eq!(summary.present_calls, 2);
        assert_eq!(summary.composite_runs, 3);
        assert_eq!(summary.composite_failures, 1);
        assert_eq!(summary.composite_skips, 1);
        assert_eq!(summary.present1_calls, 2);
        assert_eq!(summary.present1_dirty_nonempty, 1);
        assert_eq!(summary.dirty_rects, 2);
        assert_eq!(summary.composite_runs_per_present_permille(), 1_500);

        // The next window is empty until new samples arrive.
        let next = window.flush_if_due(2_200, 1_000).expect("next window due");
        assert_eq!(next.composite_count, 0);
        assert_eq!(next.present_calls, 0);
        assert_eq!(next.composite_p50_us, 0);
    }

    #[test]
    fn ticks_convert_to_microseconds() {
        assert_eq!(ticks_to_us(10_000_000, 10_000_000), 1_000_000);
        assert_eq!(ticks_to_us(1, 10_000_000), 0);
        assert_eq!(ticks_to_us(-5, 10_000_000), 0);
        assert_eq!(ticks_to_us(5, 0), 0);
    }

    #[test]
    fn composite_runs_flush_with_their_composite_sample() {
        let window = PresentWindow::new();
        window.record_present_call();
        window.record_present_call();
        assert!(window.record_drew(0, 100, 1_000).is_none());
        let summary = window
            .record_drew(100, 1_200, 1_000)
            .expect("one second elapsed");
        assert_eq!(summary.composite_count, 2);
        assert_eq!(summary.composite_runs, 2);
        assert_eq!(summary.composite_runs_per_present_permille(), 1_000);
    }

    #[test]
    fn window_counts_calls_without_a_sample_and_ratio_is_zero() {
        let window = PresentWindow::new();
        window.record_present_call();
        assert_eq!(window.present_calls.load(Ordering::Relaxed), 1);
        let summary = WindowSummary::default();
        assert_eq!(summary.composite_runs_per_present_permille(), 0);
    }

    #[test]
    fn backend_label_maps_the_documented_switches() {
        assert_eq!(parse_backend_label(None, None, None), "off");
        assert_eq!(parse_backend_label(Some("ngx"), None, None), "ngx");
        assert_eq!(parse_backend_label(Some("NGX"), None, None), "ngx");
        assert_eq!(
            parse_backend_label(Some(" streamline "), None, None),
            "streamline"
        );
        assert_eq!(parse_backend_label(None, Some("2"), None), "xess-fg-proxy");
        assert_eq!(parse_backend_label(None, Some("4x"), None), "xess-fg-proxy");
        assert_eq!(parse_backend_label(None, Some("6"), None), "xess-fg-proxy");
        assert_eq!(parse_backend_label(None, Some("1"), None), "off");
        assert_eq!(parse_backend_label(None, Some("7"), None), "off");
        assert_eq!(parse_backend_label(None, Some("off"), None), "off");
        assert_eq!(parse_backend_label(None, None, Some("1")), "fsr-fg-proxy");
        assert_eq!(parse_backend_label(None, None, Some("on")), "fsr-fg-proxy");
        assert_eq!(parse_backend_label(None, None, Some("ON")), "fsr-fg-proxy");
        assert_eq!(
            parse_backend_label(None, None, Some("TRUE")),
            "fsr-fg-proxy"
        );
        assert_eq!(parse_backend_label(None, None, Some("0")), "off");
        assert_eq!(
            parse_backend_label(Some("streamline"), Some("2"), None),
            "xess-fg-proxy"
        );
        assert_eq!(
            parse_backend_label(Some("ngx"), Some("2"), None),
            "xess-fg-proxy"
        );
        assert_eq!(
            parse_backend_label(None, Some("2"), Some("1")),
            "xess-fg-proxy"
        );
    }
}
