//! One direction of a simulated link: which datagram arrives, and when.

use std::collections::VecDeque;
use std::time::Duration;

use sixm_telemetry::MonotonicUs;

use crate::datagram::Datagram;

/// Datagrams a direction holds. When nobody receives them, the oldest are lost first.
const MAX_HELD: usize = 4096;

/// What one direction does to datagrams. The default does nothing.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LinkConfig {
    /// How long everything takes.
    pub delay: Duration,
    /// How much longer a datagram may take, at most.
    pub jitter: Duration,
    /// Share of the datagrams that are lost, from 0 to 1.
    pub loss: f64,
    /// Share of the datagrams that arrive twice, from 0 to 1.
    pub duplicate: f64,
}

impl LinkConfig {
    pub(super) fn is_direct(&self) -> bool {
        *self == Self::default()
    }
}

/// The datagrams on their way, in the order they arrive.
pub(super) struct Link {
    config: LinkConfig,
    random: SplitMix64,
    held: VecDeque<(MonotonicUs, Datagram)>,
    /// When the last datagram arrives: jitter must not let the next one overtake it.
    last_due: MonotonicUs,
}

impl Link {
    pub(super) fn new(config: LinkConfig, seed: u64) -> Self {
        Self {
            config,
            random: SplitMix64(seed),
            held: VecDeque::new(),
            last_due: MonotonicUs(i64::MIN),
        }
    }

    /// Puts a datagram on the link at `now`.
    pub(super) fn push(&mut self, now: MonotonicUs, datagram: Datagram) {
        // Always three numbers, so that a changed rate does not change the other two outcomes.
        let [loss, duplicate, jitter] = [(); 3].map(|()| self.random.unit());
        if loss < self.config.loss {
            return;
        }
        let delay = self.config.delay + self.config.jitter.mul_f64(jitter);
        let due = after(now, delay).max(self.last_due);
        self.last_due = due;
        if duplicate < self.config.duplicate {
            self.hold(due, datagram.clone());
        }
        self.hold(due, datagram);
    }

    fn hold(&mut self, due: MonotonicUs, datagram: Datagram) {
        if self.held.len() == MAX_HELD {
            self.held.pop_front();
        }
        self.held.push_back((due, datagram));
    }

    /// The next datagram that has arrived at `now`.
    pub(super) fn pop_due(&mut self, now: MonotonicUs) -> Option<Datagram> {
        let arrived = self.next_due()? <= now;
        arrived
            .then(|| self.held.pop_front())?
            .map(|(_, held)| held)
    }

    /// When the next datagram arrives.
    pub(super) fn next_due(&self) -> Option<MonotonicUs> {
        self.held.front().map(|(due, _)| *due)
    }
}

pub(super) fn after(now: MonotonicUs, delay: Duration) -> MonotonicUs {
    let delay = i64::try_from(delay.as_micros()).unwrap_or(i64::MAX);
    MonotonicUs(now.0.saturating_add(delay))
}

/// Small, fast, and the same on every platform.
struct SplitMix64(u64);

impl SplitMix64 {
    /// The next number from 0 to 1, 1 excluded.
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut bits = self.0;
        bits = (bits ^ (bits >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        bits = (bits ^ (bits >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        bits ^= bits >> 31;
        // An f64 has 53 bits of precision.
        (bits >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[cfg(test)]
mod tests {
    use sixm_telemetry::{Clock, VirtualClock};

    use super::*;

    const SEED: u64 = 0x5EED_0061;

    fn numbered(number: u32) -> Datagram {
        Datagram::from_slice(&number.to_le_bytes(), 1200).expect("four bytes")
    }

    fn number(datagram: &Datagram) -> u32 {
        u32::from_le_bytes(datagram.as_slice().try_into().expect("four bytes"))
    }

    fn lossy(loss: f64) -> LinkConfig {
        LinkConfig {
            loss,
            ..LinkConfig::default()
        }
    }

    /// The numbers that arrive out of `count` sent.
    fn arrived(config: LinkConfig, seed: u64, count: u32) -> Vec<u32> {
        let mut link = Link::new(config, seed);
        let now = MonotonicUs(0);
        let mut arrived = Vec::new();
        for sent in 0..count {
            link.push(now, numbered(sent));
            while let Some(datagram) = link.pop_due(MonotonicUs(i64::MAX)) {
                arrived.push(number(&datagram));
            }
        }
        arrived
    }

    #[test]
    fn a_datagram_and_its_answer_take_exactly_one_rtt() {
        let clock = VirtualClock::new(7, 0);
        let way = LinkConfig {
            delay: Duration::from_millis(50),
            ..LinkConfig::default()
        };
        let (mut up, mut down) = (Link::new(way, SEED), Link::new(way, !SEED));
        let mut sent_at = Vec::new();
        let mut answered = 0u32;
        while answered < 1000 {
            let now = clock.monotonic_us();
            if sent_at.len() < 1000 {
                up.push(now, numbered(sent_at.len() as u32));
                sent_at.push(now.0);
            }
            while let Some(datagram) = up.pop_due(now) {
                down.push(now, datagram);
            }
            while let Some(datagram) = down.pop_due(now) {
                assert_eq!(number(&datagram), answered, "in order, none lost");
                assert_eq!(now.0 - sent_at[answered as usize], 100_000);
                answered += 1;
            }
            clock.advance(1000);
        }
    }

    #[test]
    fn the_loss_is_the_one_asked_for_and_repeats_with_its_seed() {
        let first = arrived(lossy(0.01), SEED, 100_000);
        let lost = 100_000 - first.len();
        assert!((900..=1100).contains(&lost), "{lost} lost");
        assert_eq!(first, arrived(lossy(0.01), SEED, 100_000));
        assert_ne!(first, arrived(lossy(0.01), SEED + 1, 100_000));
        assert!(arrived(lossy(1.0), SEED, 100).is_empty());
    }

    #[test]
    fn some_datagrams_arrive_twice() {
        let config = LinkConfig {
            duplicate: 0.1,
            ..lossy(0.01)
        };
        let twice = arrived(config, SEED, 10_000);
        let extra = twice.windows(2).filter(|pair| pair[0] == pair[1]).count();
        assert!((800..=1200).contains(&extra), "{extra} doubled");
        // The rate of one does not change which ones the other takes.
        let mut once = twice;
        once.dedup();
        assert_eq!(once, arrived(lossy(0.01), SEED, 10_000));
    }

    #[test]
    fn jitter_adds_time_but_never_reorders() {
        let config = LinkConfig {
            delay: Duration::from_millis(50),
            jitter: Duration::from_millis(20),
            ..LinkConfig::default()
        };
        let mut link = Link::new(config, SEED);
        // One every 30 ms: too far apart for one to wait for another.
        let mut delays = Vec::new();
        for sent in 0..1000 {
            let now = MonotonicUs(i64::from(sent) * 30_000);
            link.push(now, numbered(sent));
            let due = link.next_due().expect("on its way");
            delays.push(due.0 - now.0);
            assert_eq!(link.pop_due(due).map(|it| number(&it)), Some(sent));
        }
        let (least, most) = (delays.iter().min(), delays.iter().max());
        assert!((50_000..52_000).contains(least.expect("some")), "{least:?}");
        assert!((68_000..=70_000).contains(most.expect("some")), "{most:?}");

        for sent in 0..1000 {
            link.push(MonotonicUs(i64::from(sent) * 100), numbered(sent));
        }
        let end = MonotonicUs(i64::MAX);
        let order: Vec<_> = std::iter::from_fn(|| link.pop_due(end)).collect();
        assert!(order.iter().map(number).eq(0..1000));
    }

    #[test]
    fn a_link_nobody_empties_keeps_the_newest() {
        let mut link = Link::new(LinkConfig::default(), SEED);
        for sent in 0..=MAX_HELD as u32 {
            link.push(MonotonicUs(0), numbered(sent));
        }
        assert_eq!(link.held.len(), MAX_HELD);
        assert_eq!(link.pop_due(MonotonicUs(0)).map(|it| number(&it)), Some(1));
    }
}
