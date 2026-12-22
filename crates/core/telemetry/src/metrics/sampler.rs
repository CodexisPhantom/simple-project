//! When the metrics of a process are sampled and written, away from its game or simulation thread
//! (observability.md §5.2 and §5.4).

use std::convert::Infallible;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use crate::clock::{Clock, MonotonicUs};

/// How often the memory of the process is read.
pub const RAM_EVERY: Duration = Duration::from_secs(5);
/// The shortest time between two metrics lines.
const LEAST_INTERVAL: Duration = Duration::from_millis(100);

/// What there is to do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Due {
    /// Read the memory of the process.
    pub ram: bool,
    /// Write a metrics line, after that.
    pub line: bool,
}

/// Knows what is due. It reads no clock.
#[derive(Clone, Copy, Debug)]
pub struct Cadence {
    interval_us: i64,
    ram_at: i64,
    line_at: i64,
}

impl Cadence {
    /// The memory is due at once, and the first line `interval` after `now`.
    pub fn new(interval: Duration, now: MonotonicUs) -> Self {
        let interval_us = as_us(interval.max(LEAST_INTERVAL));
        Self {
            interval_us,
            ram_at: now.0,
            line_at: now.0.saturating_add(interval_us),
        }
    }

    /// What is due at `now`. What was missed is not made up for.
    pub fn due(&mut self, now: MonotonicUs) -> Due {
        let is_due = |at: &mut i64, every: i64| {
            let is_due = now.0 >= *at;
            if is_due {
                // From when it was due, so that lateness does not add up.
                let missed = (now.0 - *at) / every;
                *at = at.saturating_add(every.saturating_mul(missed + 1));
            }
            is_due
        };
        Due {
            ram: is_due(&mut self.ram_at, as_us(RAM_EVERY)),
            line: is_due(&mut self.line_at, self.interval_us),
        }
    }

    /// How long nothing is due after `now`.
    pub fn wait(&self, now: MonotonicUs) -> Duration {
        let us = self.ram_at.min(self.line_at).saturating_sub(now.0);
        Duration::from_micros(u64::try_from(us).unwrap_or(0))
    }
}

fn as_us(duration: Duration) -> i64 {
    i64::try_from(duration.as_micros()).unwrap_or(i64::MAX)
}

/// Calls `step` whenever something is due, with a line every `interval`, until the other end of
/// `stop` is dropped. Then both are due once more. An error of `step` ends it.
///
/// Give it a thread of its own.
pub fn run<E>(
    interval: Duration,
    clock: &dyn Clock,
    stop: &Receiver<Infallible>,
    mut step: impl FnMut(Due) -> Result<(), E>,
) -> Result<(), E> {
    let mut cadence = Cadence::new(interval, clock.monotonic_us());
    loop {
        let due = cadence.due(clock.monotonic_us());
        if due != Due::default() {
            step(due)?;
        }
        let wait = cadence.wait(clock.monotonic_us());
        if let Err(RecvTimeoutError::Disconnected) = stop.recv_timeout(wait) {
            return step(Due {
                ram: true,
                line: true,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;
    use crate::clock::VirtualClock;

    /// How often the memory and a line were due in a minute that is looked at every `step_ms`.
    fn in_a_minute(interval: Duration, step_ms: i64) -> [u32; 2] {
        let clock = VirtualClock::new(7_000, 0);
        let mut cadence = Cadence::new(interval, clock.monotonic_us());
        let mut counts = [0; 2];
        for _ in 0..60_000 / step_ms {
            let due = cadence.due(clock.monotonic_us());
            counts[0] += u32::from(due.ram);
            counts[1] += u32::from(due.line);
            clock.advance(step_ms * 1_000);
        }
        counts
    }

    #[test]
    fn the_memory_is_read_every_five_seconds_whatever_the_interval() {
        let ten_seconds = Duration::from_secs(10);
        assert_eq!(in_a_minute(ten_seconds, 10), [12, 5]);
        // A thread that is woken late stays in step.
        assert_eq!(in_a_minute(ten_seconds, 750), [12, 5]);
        assert_eq!(in_a_minute(Duration::from_secs(1), 10), [12, 59]);
        assert_eq!(in_a_minute(Duration::ZERO, 10), [12, 599]);
    }

    #[test]
    fn a_pause_is_not_made_up_for() {
        let mut cadence = Cadence::new(Duration::from_secs(5), MonotonicUs(0));
        assert_eq!(cadence.wait(MonotonicUs(0)), Duration::ZERO);
        assert_eq!(
            cadence.due(MonotonicUs(0)),
            Due {
                ram: true,
                line: false
            }
        );
        assert_eq!(cadence.wait(MonotonicUs(1_000_000)), Duration::from_secs(4));
        let both = Due {
            ram: true,
            line: true,
        };
        assert_eq!(cadence.due(MonotonicUs(61_000_000)), both);
        assert_eq!(cadence.due(MonotonicUs(61_000_000)), Due::default());
        assert_eq!(
            cadence.wait(MonotonicUs(61_000_000)),
            Duration::from_secs(4)
        );
    }

    #[test]
    fn the_end_has_a_last_line_and_an_error_ends_it() {
        let clock = VirtualClock::new(0, 0);
        let (stop, stopped) = mpsc::channel();
        drop(stop);
        let mut steps = Vec::new();
        let hour = Duration::from_secs(3_600);
        let ended = run(hour, &clock, &stopped, |due| {
            steps.push(due);
            Ok::<_, ()>(())
        });
        assert_eq!(ended, Ok(()));
        assert_eq!(steps.iter().filter(|due| due.line).count(), 1);
        assert!(steps.last().is_some_and(|due| due.ram && due.line));

        let (_stop, stopped) = mpsc::channel();
        assert_eq!(run(hour, &clock, &stopped, |_| Err("full")), Err("full"));
    }
}
