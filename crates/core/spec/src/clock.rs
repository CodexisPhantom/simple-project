//! The time of a test: a wait is over at once, and a script that never ends is still stopped.

use std::sync::atomic::{AtomicI64, Ordering};

use sixm_telemetry::{Clock, MonotonicUs, SystemClock};

/// The clock of the system, which can skip ahead.
#[derive(Debug, Default)]
pub struct SkippingClock {
    ahead_us: AtomicI64,
}

impl SkippingClock {
    /// Goes on to `at`, unless it is later already.
    pub fn skip_to(&self, at: MonotonicUs) {
        let left = at.0 - self.monotonic_us().0;
        self.ahead_us.fetch_add(left.max(0), Ordering::Relaxed);
    }
}

impl Clock for SkippingClock {
    fn monotonic_us(&self) -> MonotonicUs {
        let ahead = self.ahead_us.load(Ordering::Relaxed);
        MonotonicUs(SystemClock.monotonic_us().0 + ahead)
    }

    fn unix_ms(&self) -> i64 {
        SystemClock.unix_ms() + self.ahead_us.load(Ordering::Relaxed) / 1000
    }
}
