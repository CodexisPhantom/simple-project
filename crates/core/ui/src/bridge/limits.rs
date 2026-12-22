//! How much one resource may say over the bridge, each way (ui.md §6).

use sixm_telemetry::MonotonicUs;

const SECOND_US: i64 = 1_000_000;

/// Bytes per second from a script to its page.
pub const SEND_BYTES_PER_SEC: u32 = 512 << 10;
/// Bytes per second from a page to its script.
pub const CALLBACK_BYTES_PER_SEC: u32 = 256 << 10;
/// Drops within a second after which the script is told.
pub const OVERLOAD_DROPS: u32 = 60;

/// A token bucket that holds what comes in a second. It counts in millionths, so that nothing is lost
/// between two looks at the clock.
#[derive(Clone, Copy, Debug)]
struct Bucket {
    per_second: i64,
    level: i64,
    filled: MonotonicUs,
}

impl Bucket {
    fn full(per_second: u32, now: MonotonicUs) -> Self {
        let per_second = i64::from(per_second);
        Self {
            per_second,
            level: per_second * SECOND_US,
            filled: now,
        }
    }

    fn fill(&mut self, now: MonotonicUs) {
        let elapsed = (now.0 - self.filled.0).clamp(0, SECOND_US);
        self.filled = now;
        let most = self.per_second * SECOND_US;
        self.level = (self.level + elapsed * self.per_second).min(most);
    }

    fn has(&self, count: i64) -> bool {
        self.level >= count * SECOND_US
    }

    fn take(&mut self, count: i64) {
        self.level -= count * SECOND_US;
    }
}

/// What one resource may still say in one direction.
#[derive(Clone, Copy, Debug)]
pub(super) struct Quota {
    messages: Bucket,
    bytes: Bucket,
}

impl Quota {
    pub fn full(messages: u32, bytes: u32, now: MonotonicUs) -> Self {
        Self {
            messages: Bucket::full(messages, now),
            bytes: Bucket::full(bytes, now),
        }
    }

    /// Takes a message of this many bytes, or nothing at all.
    pub fn take(&mut self, bytes: usize, now: MonotonicUs) -> bool {
        let bytes = i64::try_from(bytes).unwrap_or(i64::MAX / SECOND_US);
        self.messages.fill(now);
        self.bytes.fill(now);
        let has_room = self.messages.has(1) && self.bytes.has(bytes);
        if has_room {
            self.messages.take(1);
            self.bytes.take(bytes);
        }
        has_room
    }
}

/// The messages that were dropped, and who has to hear of it.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Drops {
    total: u64,
    /// Since the last line in the log.
    unsaid: u64,
    said: Option<MonotonicUs>,
    /// When the second began that `over` counts, and how many were over a limit in it.
    second: Option<MonotonicUs>,
    over: u32,
    last_over: Option<MonotonicUs>,
    /// Whether the script knows, until a second has passed without a drop.
    is_told: bool,
}

/// Whom to tell of a drop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Tell {
    /// The log, of this many.
    pub log: Option<u64>,
    /// The script, that it is too much.
    pub script: bool,
}

impl Drops {
    pub fn total(&self) -> u64 {
        self.total
    }

    /// Counts one. `is_over` says that it was one too many, and not a wrong one.
    pub fn add(&mut self, is_over: bool, now: MonotonicUs) -> Tell {
        let is_past = |since: MonotonicUs| now.0 - since.0 >= SECOND_US;
        self.total += 1;
        self.unsaid += 1;
        let mut tell = Tell::default();
        if self.said.is_none_or(is_past) {
            self.said = Some(now);
            tell.log = Some(std::mem::take(&mut self.unsaid));
        }
        if !is_over {
            return tell;
        }
        if self.last_over.replace(now).is_none_or(is_past) {
            self.is_told = false;
        }
        if self.second.is_none_or(is_past) {
            (self.second, self.over) = (Some(now), 0);
        }
        self.over += 1;
        if self.over >= OVERLOAD_DROPS && !self.is_told {
            self.is_told = true;
            tell.script = true;
        }
        tell
    }
}

#[cfg(test)]
mod tests {
    use super::{Drops, MonotonicUs, Quota};

    #[test]
    fn a_second_holds_what_it_says_and_no_more() {
        let mut quota = Quota::full(60, 1_000, MonotonicUs(0));
        for number in 1..=60 {
            assert!(quota.take(10, MonotonicUs(0)), "{number}");
        }
        assert!(!quota.take(10, MonotonicUs(0)));
        // A sixtieth of a second makes room for one.
        assert!(!quota.take(10, MonotonicUs(16_666)));
        assert!(quota.take(10, MonotonicUs(16_667)));
        assert!(!quota.take(10, MonotonicUs(16_667)));
        // However long nothing is said, the bucket holds a second.
        let later = MonotonicUs(60_000_000);
        assert_eq!((0..100).filter(|_| quota.take(10, later)).count(), 60);
    }

    #[test]
    fn one_that_does_not_fit_takes_nothing() {
        let mut quota = Quota::full(2, 1_000, MonotonicUs(0));
        assert!(!quota.take(1_001, MonotonicUs(0)));
        assert!(quota.take(1_000, MonotonicUs(0)));
        assert!(!quota.take(1, MonotonicUs(0)));
        assert!(quota.take(0, MonotonicUs(0)));
        assert!(!quota.take(0, MonotonicUs(0)));
    }

    #[test]
    fn a_flood_is_one_line_a_second_and_one_word_to_the_script() {
        let mut drops = Drops::default();
        let (mut lines, mut words, mut said) = (0, 0, 0);
        // 200 a second for five seconds.
        for number in 0..1_000 {
            let tell = drops.add(true, MonotonicUs(number * 5_000));
            lines += u32::from(tell.log.is_some());
            words += u32::from(tell.script);
            said += tell.log.unwrap_or(0);
        }
        assert_eq!((lines, words, drops.total()), (5, 1, 1_000));
        assert_eq!(said, 801, "the last second is not said yet");
        // After a pause it is news again. Wrong messages are not too many.
        let later = |number: i64| MonotonicUs(7_000_000 + number);
        assert!((0..59).all(|number| !drops.add(true, later(number)).script));
        assert!(!drops.add(false, later(60)).script);
        assert!(drops.add(true, later(61)).script);
    }
}
