//! What a tick may do to the game before the game goes on (game-adapter.md §10): as much as fits in
//! its time, in an order that never changes.

use std::sync::Arc;
use std::time::Duration;

use sixm_telemetry::Clock;

use super::{TickSink, TickStats};

/// Ticks in a row in which a queue was not finished until that is worth a line in the log.
const BEHIND: u32 = 60;

/// What an item is for. A tick runs them in this order, so that nothing holds up the state of the
/// player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Queue {
    /// Reading the state of the game.
    StateReads,
    /// The next step of everything that is being created.
    Polls,
    /// Taking away what is no longer wanted.
    Deletes,
}

impl Queue {
    /// All of them, in their order.
    pub const ALL: [Self; 3] = [Self::StateReads, Self::Polls, Self::Deletes];
}

/// The items of the ticks. Whoever has them keeps them: what does not fit is still there in the next
/// tick.
pub trait Work: Send {
    /// A tick begins.
    ///
    /// # Safety
    /// Only from the detour of the carrier, on the elected script thread, which this tick stays on
    /// until [`Self::end`].
    unsafe fn begin(&mut self, tick: TickStats);

    /// How many items of `queue` this tick still has to run.
    fn waiting(&self, queue: Queue) -> usize;

    /// Runs the next item of `queue`, after which there is one less.
    fn run_next(&mut self, queue: Queue);

    /// The tick ends.
    fn end(&mut self);
}

/// Runs the items of a tick until its time is over.
pub struct Batch<W> {
    work: W,
    clock: Arc<dyn Clock>,
    budget: Duration,
    /// For how many ticks each queue was not finished.
    behind: [u32; Queue::ALL.len()],
}

impl<W: Work> Batch<W> {
    /// A batch that begins no item once `budget` is over. One that has begun is finished.
    pub fn new(work: W, budget: Duration, clock: Arc<dyn Clock>) -> Self {
        Self {
            work,
            clock,
            budget,
            behind: [0; Queue::ALL.len()],
        }
    }

    fn run(&mut self) {
        let began = self.clock.monotonic_us().0;
        let budget = i64::try_from(self.budget.as_micros()).unwrap_or(i64::MAX);
        let has_time = || self.clock.monotonic_us().0.saturating_sub(began) < budget;
        for queue in Queue::ALL {
            while self.work.waiting(queue) > 0 && has_time() {
                self.work.run_next(queue);
            }
        }
        for (queue, behind) in Queue::ALL.into_iter().zip(&mut self.behind) {
            let waiting = self.work.waiting(queue);
            if waiting == 0 {
                *behind = 0;
                continue;
            }
            *behind = behind.saturating_add(1);
            if *behind == BEHIND {
                let budget_us = budget;
                tracing::warn!(?queue, waiting, budget_us, "no time for all of a tick");
            }
        }
    }
}

impl<W: Work> TickSink for Batch<W> {
    unsafe fn on_tick(&mut self, tick: TickStats) {
        // SAFETY: the caller is the ticker, and `end` comes before this returns.
        unsafe { self.work.begin(tick) };
        self.run();
        self.work.end();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use sixm_telemetry::VirtualClock;

    use super::*;

    /// Items that only take time, and what was done.
    struct Items {
        clock: Arc<VirtualClock>,
        queues: [VecDeque<i64>; 3],
        done: Vec<(Queue, i64)>,
        is_open: bool,
    }

    impl Work for Items {
        unsafe fn begin(&mut self, _: TickStats) {
            self.is_open = true;
        }

        fn waiting(&self, queue: Queue) -> usize {
            self.queues[queue as usize].len()
        }

        fn run_next(&mut self, queue: Queue) {
            assert!(self.is_open);
            let took = self.queues[queue as usize].pop_front().expect("counted");
            self.clock.advance(took);
            self.done.push((queue, took));
        }

        fn end(&mut self) {
            self.is_open = false;
        }
    }

    /// A batch of 500 µs whose items take as long as their numbers say.
    fn batch(queues: [&[i64]; 3]) -> Batch<Items> {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let work = Items {
            clock: Arc::clone(&clock),
            queues: queues.map(|queue| queue.iter().copied().collect()),
            done: Vec::new(),
            is_open: false,
        };
        Batch::new(work, Duration::from_micros(500), clock)
    }

    /// One tick, and what it did.
    fn tick(batch: &mut Batch<Items>) -> Vec<(Queue, i64)> {
        // SAFETY: there is no game.
        unsafe { batch.on_tick(TickStats::default()) };
        assert!(!batch.work.is_open);
        std::mem::take(&mut batch.work.done)
    }

    use Queue::{Deletes, Polls, StateReads};

    #[test]
    fn queue_order_is_state_reads_then_polls_then_deletes() {
        let mut batch = batch([&[1, 2], &[3], &[4, 5]]);
        let expected = [
            (StateReads, 1),
            (StateReads, 2),
            (Polls, 3),
            (Deletes, 4),
            (Deletes, 5),
        ];
        assert_eq!(tick(&mut batch), expected);
    }

    #[test]
    fn batch_stops_when_the_budget_is_spent() {
        let mut batch = batch([&[100], &[399, 1, 7], &[8]]);
        assert_eq!(
            tick(&mut batch),
            [(StateReads, 100), (Polls, 399), (Polls, 1)]
        );
    }

    #[test]
    fn deferred_items_run_on_the_next_tick() {
        let mut batch = batch([&[], &[600, 7], &[8]]);
        assert_eq!(tick(&mut batch), [(Polls, 600)]);
        batch.work.queues[0].push_back(1);
        assert_eq!(
            tick(&mut batch),
            [(StateReads, 1), (Polls, 7), (Deletes, 8)]
        );
    }

    #[test]
    fn budget_is_read_from_data_not_hardcoded() {
        let mut batch = batch([&[1], &[2], &[3]]);
        batch.budget = Duration::ZERO;
        assert_eq!(tick(&mut batch), []);
        batch.budget = Duration::from_micros(2);
        assert_eq!(tick(&mut batch), [(StateReads, 1), (Polls, 2)]);
    }

    #[test]
    fn a_queue_counts_as_behind_until_it_is_finished_once() {
        let mut batch = batch([&[], &[500; 70], &[1]]);
        for _ in 0..69 {
            tick(&mut batch);
        }
        assert_eq!(batch.behind, [0, 69, 69]);
        tick(&mut batch);
        assert_eq!(batch.behind, [0, 0, 70]);
        tick(&mut batch);
        assert_eq!(batch.behind, [0; 3]);
    }
}
