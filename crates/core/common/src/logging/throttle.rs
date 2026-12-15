//! A rate limiter for repetitive log lines: at most one event per interval.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Allows the first call, then at most one call per `interval`.
pub struct Throttle {
    interval: Duration,
    last: Mutex<Option<Instant>>,
}

impl Throttle {
    /// Create a throttle allowing one event per `interval`.
    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            last: Mutex::new(None),
        }
    }

    /// The configured minimum interval between two allowed events.
    pub fn interval(&self) -> Duration {
        self.interval
    }

    /// Report whether the caller may log now. The first call returns `true`; later calls
    /// return `true` only once `interval` has elapsed since the last allowed call.
    pub fn allow(&self) -> bool {
        let mut last = self.last.lock().unwrap_or_else(|error| error.into_inner());
        let now = Instant::now();
        match *last {
            Some(previous) if now.duration_since(previous) < self.interval => false,
            _ => {
                *last = Some(now);
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Throttle;
    use std::time::Duration;

    #[test]
    fn emits_once_per_interval() {
        let throttle = Throttle::new(Duration::from_millis(50));
        assert_eq!(throttle.interval(), Duration::from_millis(50));
        assert!(throttle.allow());
        assert!(!throttle.allow());
        assert!(!throttle.allow());
        std::thread::sleep(Duration::from_millis(60));
        assert!(throttle.allow());
        assert!(!throttle.allow());
    }

    #[test]
    fn zero_interval_always_allows() {
        let throttle = Throttle::new(Duration::ZERO);
        assert!(throttle.allow());
        assert!(throttle.allow());
    }
}
