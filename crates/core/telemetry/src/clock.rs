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
    /// Wall-clock Unix time in milliseconds.
    fn unix_ms(&self) -> i64;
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

impl Clock for SystemClock {
    fn monotonic_us(&self) -> MonotonicUs {
        // All instances share one process-wide origin (the first read), so
        // readings are comparable across instances.
        let elapsed = process_start().elapsed();
        MonotonicUs(i64::try_from(elapsed.as_micros()).unwrap_or(i64::MAX))
    }

    fn unix_ms(&self) -> i64 {
        match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(elapsed) => saturated_ms(elapsed),
            Err(err) => saturated_ms(err.duration()).saturating_neg(),
        }
    }
}

/// A clock that moves only when the driver says so, for replays and tests.
#[derive(Debug, Default)]
pub struct VirtualClock {
    monotonic_us: AtomicI64,
    unix_ms: AtomicI64,
}

impl VirtualClock {
    /// A clock starting at the given monotonic and Unix readings.
    pub const fn new(monotonic_us: i64, unix_ms: i64) -> Self {
        Self {
            monotonic_us: AtomicI64::new(monotonic_us),
            unix_ms: AtomicI64::new(unix_ms),
        }
    }

    /// Move both readings by `us` microseconds (the replay driver is the only
    /// caller; a negative step moves the clock backwards).
    pub fn advance(&self, us: i64) {
        self.monotonic_us.fetch_add(us, Ordering::Relaxed);
        self.unix_ms.fetch_add(us, Ordering::Relaxed);
    }

    /// Set the Unix reading to `monotonic + offset_us`. The monotonic reading
    /// does not move, so a clock correction never looks like elapsed time.
    pub fn set_offset(&self, offset_us: i64) {
        let monotonic_us = self.monotonic_us.load(Ordering::Relaxed);
        self.unix_ms
            .store(monotonic_us.wrapping_add(offset_us), Ordering::Relaxed);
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
        assert_eq!(clock.unix_ms(), 1_700_000_000_500);
    }

    #[test]
    fn set_offset_moves_unix_but_not_monotonic() {
        let clock = VirtualClock::new(2_000, 60_000);
        clock.set_offset(10_000);
        assert_eq!(clock.monotonic_us(), MonotonicUs(2_000));
        assert_eq!(clock.unix_ms(), 12_000);
    }

    #[test]
    fn system_clock_reports_current_unix_ms_and_non_decreasing_monotonic() {
        let clock = SystemClock;
        assert!(clock.unix_ms() > 0);
        let first = clock.monotonic_us();
        assert!(first >= MonotonicUs(0));
        assert!(clock.monotonic_us() >= first);
    }
}
