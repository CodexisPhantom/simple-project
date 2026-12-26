//! The clock abstraction: the one place wall-clock and monotonic reads live.
//!
//! Production injects [`SystemClock`]; a replay injects [`VirtualClock`],
//! advanced only by the driver (observability.md §7.5). No other crate reads
//! `Instant::now` or `SystemTime::now` directly.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A monotonic reading in microseconds. The origin is unspecified: only
/// differences between two readings from the same clock are meaningful.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MonotonicUs(pub i64);

/// The time source every other crate reads instead of the system clock.
pub trait Clock: Send + Sync {
    /// Monotonic microseconds; never decreases on [`SystemClock`].
    fn monotonic_us(&self) -> MonotonicUs;
    /// The same in nanoseconds, for what takes less than a microsecond. Only as fine as
    /// [`Self::monotonic_us`] where the clock has nothing better.
    fn monotonic_ns(&self) -> i64 {
        self.monotonic_us().0.saturating_mul(1_000)
    }
    /// Wall-clock Unix time in milliseconds.
    fn unix_ms(&self) -> i64;
    /// Microseconds of processor time the calling thread has used. `None` where that cannot be
    /// told, and then only the time that passed can be gone by.
    fn thread_cpu_us(&self) -> Option<i64> {
        None
    }
}

/// The production clock, backed by `std` only (portable, no Windows API).
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

fn process_start() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

fn saturated_ms(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

fn saturating_fetch_add(value: &AtomicI64, delta: i64) {
    let mut current = value.load(Ordering::Relaxed);
    loop {
        let next = current.saturating_add(delta);
        if next == current {
            return;
        }
        match value.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return,
            Err(actual) => current = actual,
        }
    }
}

impl Clock for SystemClock {
    fn monotonic_us(&self) -> MonotonicUs {
        // All instances share one process-wide origin (the first read), so
        // readings are comparable across instances.
        let elapsed = process_start().elapsed();
        MonotonicUs(i64::try_from(elapsed.as_micros()).unwrap_or(i64::MAX))
    }

    fn monotonic_ns(&self) -> i64 {
        i64::try_from(process_start().elapsed().as_nanos()).unwrap_or(i64::MAX)
    }

    fn thread_cpu_us(&self) -> Option<i64> {
        sixm_thread_time::cpu_us()
    }

    fn unix_ms(&self) -> i64 {
        match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(elapsed) => saturated_ms(elapsed),
            Err(err) => saturated_ms(err.duration()).saturating_neg(),
        }
    }
}

/// A clock that moves only when the driver says so, for replays and tests.
///
/// Unit rule: `advance` and `set_offset` take microseconds, while
/// [`Clock::unix_ms`] returns milliseconds. Conversion is truncating
/// division by 1000 (toward zero), and the sub-millisecond remainder is
/// retained inside the clock, so repeated sub-millisecond advances
/// accumulate instead of vanishing: 1000 advances of 1 µs move `unix_ms`
/// by exactly 1. All arithmetic saturates at the `i64` bounds instead of
/// wrapping.
#[derive(Debug, Default)]
pub struct VirtualClock {
    monotonic_us: AtomicI64,
    unix_ms: AtomicI64,
    /// Sub-millisecond remainder of the Unix reading, in microseconds after
    /// truncating division by 1000 (range -999..=999). Retained so small
    /// `advance` steps are not lost.
    unix_remainder_us: AtomicI64,
}

impl VirtualClock {
    /// A clock starting at the given monotonic (microseconds) and Unix
    /// (milliseconds) readings.
    pub const fn new(monotonic_us: i64, unix_ms: i64) -> Self {
        Self {
            monotonic_us: AtomicI64::new(monotonic_us),
            unix_ms: AtomicI64::new(unix_ms),
            unix_remainder_us: AtomicI64::new(0),
        }
    }

    /// Move the monotonic reading by `us` microseconds and the Unix reading
    /// by the whole milliseconds in `us` (the unit rule on [`VirtualClock`];
    /// the sub-millisecond remainder carries into the next call). The replay
    /// driver is the only caller; a negative step moves the clock backwards.
    pub fn advance(&self, us: i64) {
        saturating_fetch_add(&self.monotonic_us, us);
        loop {
            let remainder = self.unix_remainder_us.load(Ordering::Relaxed);
            let combined = remainder.saturating_add(us);
            let swapped = self.unix_remainder_us.compare_exchange_weak(
                remainder,
                combined % 1_000,
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
            if swapped.is_ok() {
                let elapsed_ms = combined / 1_000;
                if elapsed_ms != 0 {
                    saturating_fetch_add(&self.unix_ms, elapsed_ms);
                }
                break;
            }
        }
    }

    /// Set the Unix reading to `monotonic + offset_us`, converted from
    /// microseconds to milliseconds by truncating division by 1000. The
    /// sub-millisecond remainder of the sum is retained, so a following
    /// [`advance`](Self::advance) continues from the exact microsecond
    /// instant. The monotonic reading does not move, so a clock correction
    /// never looks like elapsed time.
    pub fn set_offset(&self, offset_us: i64) {
        let total_us = self
            .monotonic_us
            .load(Ordering::Relaxed)
            .saturating_add(offset_us);
        self.unix_remainder_us
            .store(total_us % 1_000, Ordering::Relaxed);
        self.unix_ms.store(total_us / 1_000, Ordering::Relaxed);
    }
}

impl Clock for VirtualClock {
    fn monotonic_us(&self) -> MonotonicUs {
        MonotonicUs(self.monotonic_us.load(Ordering::Relaxed))
    }

    fn unix_ms(&self) -> i64 {
        self.unix_ms.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::{Clock, MonotonicUs, SystemClock, VirtualClock};

    #[test]
    fn virtual_clock_advances_monotonic_and_unix() {
        let clock = VirtualClock::new(1_000, 1_700_000_000_000);
        clock.advance(500);
        assert_eq!(clock.monotonic_us(), MonotonicUs(1_500));
        // 500 µs is below one whole millisecond: the Unix reading in
        // milliseconds does not move; the remainder is retained.
        assert_eq!(clock.unix_ms(), 1_700_000_000_000);
    }

    #[test]
    fn advance_1000_us_moves_unix_by_1_ms() {
        let clock = VirtualClock::new(0, 5_000);
        clock.advance(1_000);
        assert_eq!(clock.monotonic_us(), MonotonicUs(1_000));
        assert_eq!(clock.unix_ms(), 5_001);
    }

    #[test]
    fn repeated_1_us_advances_accumulate_to_1_ms() {
        let clock = VirtualClock::new(0, 5_000);
        for _ in 0..1_000 {
            clock.advance(1);
        }
        assert_eq!(clock.monotonic_us(), MonotonicUs(1_000));
        assert_eq!(clock.unix_ms(), 5_001);

        for _ in 0..1_000 {
            clock.advance(-1);
        }
        assert_eq!(clock.monotonic_us(), MonotonicUs(0));
        assert_eq!(clock.unix_ms(), 5_000);
    }

    #[test]
    fn set_offset_moves_unix_but_not_monotonic() {
        let clock = VirtualClock::new(2_000, 60_000);
        clock.set_offset(10_000);
        assert_eq!(clock.monotonic_us(), MonotonicUs(2_000));
        // (2_000 µs monotonic + 10_000 µs offset) / 1000 µs per ms = 12 ms.
        assert_eq!(clock.unix_ms(), 12);
    }

    #[test]
    fn set_offset_converts_microseconds_and_keeps_the_remainder() {
        let clock = VirtualClock::new(1_500, 0);
        clock.set_offset(400);
        // (1_500 + 400) µs truncates to 1 ms; 900 µs remain pending.
        assert_eq!(clock.monotonic_us(), MonotonicUs(1_500));
        assert_eq!(clock.unix_ms(), 1);
        clock.advance(100);
        assert_eq!(clock.monotonic_us(), MonotonicUs(1_600));
        assert_eq!(clock.unix_ms(), 2);
    }

    #[test]
    fn advance_saturates_at_i64_bounds_instead_of_wrapping() {
        let clock = VirtualClock::new(i64::MAX - 500, i64::MAX - 1);
        clock.advance(1_000);
        assert_eq!(clock.monotonic_us(), MonotonicUs(i64::MAX));
        assert_eq!(clock.unix_ms(), i64::MAX);
        clock.advance(1_000);
        assert_eq!(clock.monotonic_us(), MonotonicUs(i64::MAX));
        assert_eq!(clock.unix_ms(), i64::MAX);

        let clock = VirtualClock::new(i64::MIN + 500, i64::MIN + 1);
        clock.advance(-1_000);
        assert_eq!(clock.monotonic_us(), MonotonicUs(i64::MIN));
        assert_eq!(clock.unix_ms(), i64::MIN);
    }

    #[test]
    fn set_offset_saturates_at_i64_bounds_instead_of_wrapping() {
        let clock = VirtualClock::new(i64::MAX - 10, 0);
        clock.set_offset(1_000);
        assert_eq!(clock.monotonic_us(), MonotonicUs(i64::MAX - 10));
        assert_eq!(clock.unix_ms(), i64::MAX / 1_000);
    }

    #[test]
    fn system_clock_reports_current_unix_ms_and_non_decreasing_monotonic() {
        let clock = SystemClock;
        assert!(clock.unix_ms() > 0);
        let first = clock.monotonic_us();
        assert!(first >= MonotonicUs(0));
        assert!(clock.monotonic_us() >= first);
        assert!(clock.monotonic_ns() / 1_000 >= first.0);
    }
}
