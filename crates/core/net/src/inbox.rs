//! The received datagrams of one connection, between its network task and the simulation thread.
//!
//! A flood is stopped here, before a byte is decoded (networking.md §2.4): a token bucket lets the
//! honest rate through and more, and the inbox holds a bounded number of datagrams. A full one
//! loses its oldest, because the newest state is the one that matters.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use sixm_telemetry::Clock;
use sixm_telemetry::metrics::Counter;

use crate::datagram::Datagram;

/// Datagrams per second a client may keep sending: five times one state update per tick.
pub const DATAGRAMS_PER_SECOND: u32 = 150;
/// Datagrams a client may send at once, after a silence.
pub const DATAGRAM_BURST: u32 = 300;
/// Datagrams an inbox holds.
pub const INBOX_CAPACITY: usize = 1_024;

/// Places a queue keeps for the next tick. A client sends one datagram a tick, and what a burst
/// took beyond this is given back.
const PLACES_KEPT: usize = 4;

/// One token in the unit of the bucket, so that a refill has no remainder.
const TOKEN: u64 = 1_000_000;

/// Creates the inbox of a connection. `dropped` counts every datagram that is lost in it.
pub fn inbox(clock: Arc<dyn Clock>, dropped: Counter) -> (InboxWriter, Inbox) {
    let state = Arc::new(Mutex::new(State::default()));
    let writer = InboxWriter {
        state: Arc::clone(&state),
        bucket: Bucket::full(clock.monotonic_us().0),
        clock,
        dropped,
    };
    let inbox = Inbox {
        state,
        taken: VecDeque::new(),
    };
    (writer, inbox)
}

#[derive(Default)]
struct State {
    datagrams: VecDeque<Datagram>,
    flooded: bool,
}

/// The side of the network task.
pub struct InboxWriter {
    state: Arc<Mutex<State>>,
    bucket: Bucket,
    clock: Arc<dyn Clock>,
    dropped: Counter,
}

impl InboxWriter {
    /// Keeps a received datagram for the next tick, unless the client sends too many.
    pub fn receive(&mut self, datagram: Datagram) {
        let allowed = self.bucket.take(self.clock.monotonic_us().0);
        let mut state = lock(&self.state);
        if !allowed {
            state.flooded = true;
            self.dropped.add(1);
            return;
        }
        if state.datagrams.len() == INBOX_CAPACITY {
            state.datagrams.pop_front();
            self.dropped.add(1);
        }
        state.datagrams.push_back(datagram);
    }
}

/// The side of the simulation thread.
pub struct Inbox {
    state: Arc<Mutex<State>>,
    /// Swapped with the shared queue, so that the lock is held for a moment only and neither side
    /// allocates once both have grown.
    taken: VecDeque<Datagram>,
}

impl Inbox {
    /// Takes what arrived since the last call, oldest first, and whether the client sent more than
    /// it may.
    pub fn take(&mut self) -> (impl Iterator<Item = Datagram> + '_, bool) {
        self.taken.clear();
        // It becomes the shared queue now, and the other one comes here at the next call.
        self.taken.shrink_to(PLACES_KEPT);
        let flooded = {
            let mut state = lock(&self.state);
            std::mem::swap(&mut state.datagrams, &mut self.taken);
            std::mem::take(&mut state.flooded)
        };
        (self.taken.drain(..), flooded)
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts full, and refills with time up to the burst.
struct Bucket {
    level: u64,
    refilled_us: i64,
}

impl Bucket {
    const CAPACITY: u64 = DATAGRAM_BURST as u64 * TOKEN;

    fn full(now_us: i64) -> Self {
        Self {
            level: Self::CAPACITY,
            refilled_us: now_us,
        }
    }

    fn take(&mut self, now_us: i64) -> bool {
        let elapsed = u64::try_from(now_us.saturating_sub(self.refilled_us)).unwrap_or(0);
        self.refilled_us = self.refilled_us.max(now_us);
        let refill = elapsed.saturating_mul(u64::from(DATAGRAMS_PER_SECOND));
        self.level = self.level.saturating_add(refill).min(Self::CAPACITY);
        let allowed = self.level >= TOKEN;
        if allowed {
            self.level -= TOKEN;
        }
        allowed
    }
}

#[cfg(test)]
mod tests {
    use sixm_telemetry::VirtualClock;
    use sixm_telemetry::metrics::{Registry, names};

    use super::*;

    const SECOND_US: i64 = 1_000_000;

    fn new() -> (Arc<VirtualClock>, Counter, InboxWriter, Inbox) {
        let clock = Arc::new(VirtualClock::new(5, 0));
        let dropped = Registry::new()
            .counter(names::SERVER_DATAGRAMS_DROPPED_TOTAL)
            .expect("new registry");
        let (writer, inbox) = inbox(clock.clone(), dropped);
        (clock, dropped, writer, inbox)
    }

    fn numbered(number: u32) -> Datagram {
        Datagram::from_slice(&number.to_le_bytes(), 64).expect("four bytes")
    }

    fn take(inbox: &mut Inbox) -> (Vec<u32>, bool) {
        let (datagrams, flooded) = inbox.take();
        let number = |it: Datagram| u32::from_le_bytes(it.as_slice().try_into().expect("four"));
        (datagrams.map(number).collect(), flooded)
    }

    #[test]
    fn datagram_bucket_never_drops_a_client_that_sends_each_tick() {
        let (clock, dropped, mut writer, mut inbox) = new();
        for tick in 0..30 * 60 {
            writer.receive(numbered(tick));
            assert_eq!(take(&mut inbox), (vec![tick], false));
            clock.advance(33_333);
        }
        // Ten seconds that arrive at once, after the link was stuck.
        for tick in 0..DATAGRAM_BURST {
            writer.receive(numbered(tick));
        }
        assert_eq!(take(&mut inbox), ((0..DATAGRAM_BURST).collect(), false));
        assert_eq!(dropped.get(), 0);
    }

    #[test]
    fn datagram_bucket_admits_the_burst_and_drops_the_rest() {
        let (clock, dropped, mut writer, mut inbox) = new();
        for number in 0..1000 {
            writer.receive(numbered(number));
        }
        assert_eq!(take(&mut inbox), ((0..DATAGRAM_BURST).collect(), true));
        assert_eq!(dropped.get(), 700);
        assert_eq!(take(&mut inbox), (vec![], false), "it is told once");

        // One token takes 1/150 s, not a microsecond less.
        clock.advance(6_666);
        writer.receive(numbered(1));
        assert_eq!(take(&mut inbox), (vec![], true));
        clock.advance(1);
        writer.receive(numbered(2));
        writer.receive(numbered(3));
        assert_eq!(take(&mut inbox), (vec![2], true));

        // A flood that goes on gets the sustained rate and no more.
        let mut admitted = 0;
        for _ in 0..10_000 {
            clock.advance(SECOND_US / 1000);
            writer.receive(numbered(0));
            admitted += take(&mut inbox).0.len();
        }
        assert!((1_499..=1_501).contains(&admitted), "{admitted}");
    }

    #[test]
    fn a_full_inbox_loses_its_oldest_datagrams() {
        let (clock, dropped, mut writer, mut inbox) = new();
        let sent = INBOX_CAPACITY as u32 + 10;
        for number in 0..sent {
            // Slow enough for the bucket: it is the simulation that is stuck.
            clock.advance(10_000);
            writer.receive(numbered(number));
        }
        assert_eq!(take(&mut inbox), ((10..sent).collect(), false));
        assert_eq!(dropped.get(), 10);
    }

    #[test]
    fn the_places_of_a_burst_are_given_back() {
        let (_, _, mut writer, mut inbox) = new();
        for number in 0..DATAGRAM_BURST {
            writer.receive(numbered(number));
        }
        assert_eq!(take(&mut inbox).0.len(), DATAGRAM_BURST as usize);
        take(&mut inbox);
        take(&mut inbox);
        assert!(inbox.taken.capacity() <= PLACES_KEPT);
        assert!(lock(&inbox.state).datagrams.capacity() <= PLACES_KEPT);
    }

    #[test]
    fn a_clock_that_goes_back_gives_nothing() {
        let (clock, _, mut writer, mut inbox) = new();
        for number in 0..DATAGRAM_BURST {
            writer.receive(numbered(number));
        }
        take(&mut inbox);
        clock.advance(-SECOND_US);
        writer.receive(numbered(1));
        clock.advance(SECOND_US);
        writer.receive(numbered(2));
        assert_eq!(take(&mut inbox), (vec![], true));
    }
}
