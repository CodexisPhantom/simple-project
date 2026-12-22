//! Input forwarding decision and the bounded SPSC queue drained by the UI backend
//! (game-adapter.md §15, ui.md §7).
//!
//! While captured, the game sees only the "up" state, and input events go to the single UI sink
//! through a bounded lock-free queue. The producer role is the single-owner [`EventProducer`]
//! handle and the consumer role is the unique [`Subscription`]. Both handles are `Send` but not
//! `Sync`, and the queue protocol admits exactly one of each; a full queue drops the newest event
//! and counts it rather than blocking the game thread.

use std::cell::{Cell, UnsafeCell};
use std::marker::PhantomData;
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use sixm_game_api::InputEvent;

use super::{
    CAPTURED_BIT, FLAGS_MASK, SINK_ATTACHED_BIT, SINK_CLOSING_BIT, STATE, bump_ui_epoch,
    released_state, ui_epoch,
};
use crate::error::{Error, Result};

/// Capacity of the bounded event queue; a power of two so the index mask is cheap.
pub const QUEUE_CAPACITY: usize = 256;

/// Where an input event goes under the current capture state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Forwarding {
    /// Not captured: the game keeps input.
    Game,
    /// Captured with a live UI sink: input goes to the UI queue.
    UiSink,
    /// Captured but no sink can take the event (no subscriber, a full queue, or a stale UI epoch):
    /// the game is still blocked and the event is dropped.
    Nobody,
}

#[derive(Clone, Copy)]
struct QueuedEvent {
    epoch: u32,
    event: InputEvent,
}

struct SpscQueue {
    // SAFETY invariant: `head` is written only by the single consumer and `tail` only by the
    // single producer; a slot is written before `tail` is published with Release and read after
    // `tail` is observed with Acquire. `QueuedEvent` is `Copy`, so the consumer can leave the slot
    // contents in place until `head` advances.
    slots: [UnsafeCell<MaybeUninit<QueuedEvent>>; QUEUE_CAPACITY],
    head: AtomicUsize,
    tail: AtomicUsize,
}

// SAFETY: the queue is private and reachable only through the single-owner `EventProducer` and the
// unique `Subscription`, both of which are `!Sync`. The only mutation paths are
// `EventProducer::forward` (single producer), `Subscription::drain` and `Subscription::drop`
// (single consumer); `is_full` only performs atomic loads.
unsafe impl Sync for SpscQueue {}

impl SpscQueue {
    const fn new() -> Self {
        Self {
            slots: [const { UnsafeCell::new(MaybeUninit::uninit()) }; QUEUE_CAPACITY],
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    fn is_full(&self) -> bool {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        tail.wrapping_sub(head) >= QUEUE_CAPACITY
    }

    /// Push one event tagged with its UI epoch; returns `false` when the queue is full. Only the
    /// single producer (`EventProducer::forward`) may call this.
    fn push(&self, epoch: u32, event: InputEvent) -> bool {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        if tail.wrapping_sub(head) >= QUEUE_CAPACITY {
            return false;
        }
        let index = tail & (QUEUE_CAPACITY - 1);
        // SAFETY: `tail - head < QUEUE_CAPACITY` means this slot is free; the single producer is
        // the only writer and publishes it with the Release store to `tail` below.
        unsafe {
            (*self.slots[index].get()).write(QueuedEvent { epoch, event });
        }
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        true
    }

    /// Drain at most `out.capacity() - out.len()` events for `epoch` into `out` without
    /// reallocating it, discarding events tagged with an older UI epoch. Only the single consumer
    /// (`Subscription::drain`) may call this.
    fn drain(&self, epoch: u32, out: &mut Vec<InputEvent>) -> usize {
        let room = out.capacity().saturating_sub(out.len());
        let mut head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        let start = head;
        let mut copied = 0usize;
        while copied < room && head != tail {
            let index = head & (QUEUE_CAPACITY - 1);
            // SAFETY: `head != tail` means the producer published this slot with Release; the
            // single consumer reads it and does not free anything because `QueuedEvent` is `Copy`.
            let queued = unsafe { (*self.slots[index].get()).assume_init() };
            head = head.wrapping_add(1);
            if queued.epoch == epoch {
                out.push(queued.event);
                copied += 1;
            }
        }
        if head != start {
            self.head.store(head, Ordering::Release);
        }
        copied
    }

    /// Discard every queued event. Only the single consumer (`Subscription::drop`/`subscribe`)
    /// may call this.
    fn clear(&self) {
        let tail = self.tail.load(Ordering::Acquire);
        self.head.store(tail, Ordering::Release);
    }
}

static QUEUE: SpscQueue = SpscQueue::new();
static PRODUCER_ATTACHED: AtomicBool = AtomicBool::new(false);
static DROPPED_EVENTS: AtomicU64 = AtomicU64::new(0);

/// Subscribe the single UI backend that drains the event queue.
///
/// Dropping the returned [`Subscription`] while input is captured is a UI-side fault: it clears
/// both the sink and capture bits atomically, discards pending events, and releases capture with
/// the [`UiClose`](super::ReleaseTrigger::UiClose) trigger so the game gets input back on the next
/// poll (one frame at most). A new subscription always starts with an empty queue.
pub fn subscribe() -> Result<Subscription> {
    loop {
        let state = STATE.load(Ordering::Acquire);
        if state & FLAGS_MASK != 0 {
            return Err(Error::Unavailable("input UI sink already subscribed"));
        }
        let next = bump_ui_epoch(state) | SINK_ATTACHED_BIT;
        if STATE
            .compare_exchange_weak(state, next, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let epoch = ui_epoch(next);
            QUEUE.clear();
            return Ok(Subscription {
                epoch,
                _not_sync: PhantomData,
            });
        }
    }
}

/// The single consumer handle of the input event queue.
///
/// `Send` so the UI backend can own it on its thread, but not `Sync`: draining and dropping must
/// never happen concurrently from two threads.
pub struct Subscription {
    epoch: u32,
    _not_sync: PhantomData<Cell<()>>,
}

impl Subscription {
    /// Appends at most `out.capacity() - out.len()` pending events for this subscription's UI
    /// epoch to `out`, without clearing its existing contents or reallocating, and returns the
    /// number appended.
    pub fn drain(&mut self, out: &mut Vec<InputEvent>) -> usize {
        QUEUE.drain(self.epoch, out)
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let (closing, was_captured) = loop {
            let state = STATE.load(Ordering::Acquire);
            let was_captured = state & CAPTURED_BIT != 0;
            let released = if was_captured {
                released_state(state, super::ReleaseTrigger::UiClose)
            } else {
                state
            };
            let next = (bump_ui_epoch(released) & !FLAGS_MASK) | SINK_CLOSING_BIT;
            if STATE
                .compare_exchange_weak(state, next, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                break (next, was_captured);
            }
        };
        QUEUE.clear();
        // The closing flag stays set until the queue is clear, and no other transition acts while
        // it is set; the trigger and epoch are already part of `closing`.
        STATE.store(closing & !SINK_CLOSING_BIT, Ordering::Release);
        if was_captured {
            super::log_release(super::ReleaseTrigger::UiClose);
        }
    }
}

/// The single-owner producer handle of the input event queue.
///
/// `Send` so the owner can move between threads, but not `Sync`: only one thread may call
/// [`forward`](Self::forward) at a time. Hook callbacks may run on several game threads, so they
/// must route events to the owner thread or serialize access to the handle externally.
pub struct EventProducer {
    _not_sync: PhantomData<Cell<()>>,
}

impl EventProducer {
    /// Route one event according to [`forwarding`], pushing it to the UI queue when the decision
    /// is [`Forwarding::UiSink`]. A dropped captured event increments [`dropped_events`].
    pub fn forward(&self, event: InputEvent) -> Forwarding {
        self.route(STATE.load(Ordering::Acquire), event)
    }

    fn route(&self, state: u64, event: InputEvent) -> Forwarding {
        match decide(state, QUEUE.is_full()) {
            Forwarding::Game => Forwarding::Game,
            Forwarding::Nobody => {
                DROPPED_EVENTS.fetch_add(1, Ordering::Relaxed);
                Forwarding::Nobody
            }
            Forwarding::UiSink => {
                let epoch = ui_epoch(state);
                if !QUEUE.push(epoch, event) {
                    DROPPED_EVENTS.fetch_add(1, Ordering::Relaxed);
                    return Forwarding::Nobody;
                }
                // If the UI epoch moved while this event was in flight, it is stale: the new
                // subscription discards it by epoch, and no sink accepted it.
                let after = STATE.load(Ordering::Acquire);
                if ui_epoch(after) != epoch || after & SINK_ATTACHED_BIT == 0 {
                    DROPPED_EVENTS.fetch_add(1, Ordering::Relaxed);
                    Forwarding::Nobody
                } else {
                    Forwarding::UiSink
                }
            }
        }
    }
}

impl Drop for EventProducer {
    fn drop(&mut self) {
        PRODUCER_ATTACHED.store(false, Ordering::Release);
    }
}

/// Claim the single-owner event producer handle.
///
/// Fails with [`Error::Unavailable`] while another `EventProducer` is alive. Dropping the handle
/// releases the producer role.
pub fn producer() -> Result<EventProducer> {
    if PRODUCER_ATTACHED.swap(true, Ordering::AcqRel) {
        return Err(Error::Unavailable("input event producer already attached"));
    }
    Ok(EventProducer {
        _not_sync: PhantomData,
    })
}

/// Whether a UI sink is currently subscribed.
pub fn sink_attached() -> bool {
    STATE.load(Ordering::Acquire) & SINK_ATTACHED_BIT != 0
}

fn decide(state: u64, queue_full: bool) -> Forwarding {
    if state & CAPTURED_BIT == 0 {
        Forwarding::Game
    } else if state & SINK_ATTACHED_BIT == 0 || queue_full {
        Forwarding::Nobody
    } else {
        Forwarding::UiSink
    }
}

/// The current forwarding decision for an input event.
pub fn forwarding() -> Forwarding {
    decide(STATE.load(Ordering::Acquire), QUEUE.is_full())
}

/// Number of captured events dropped because the queue was full, no sink was attached or the UI
/// epoch changed while the event was in flight.
pub fn dropped_events() -> u64 {
    DROPPED_EVENTS.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use sixm_game_api::{InputEvent, Key};

    use super::super::capture;
    use super::{
        Forwarding, QUEUE, QUEUE_CAPACITY, SpscQueue, dropped_events, producer, subscribe,
    };

    fn key(index: u16) -> InputEvent {
        InputEvent::KeyDown(Key(index))
    }

    const EPOCH: u32 = 7;

    #[test]
    fn queue_is_bounded_and_preserves_order() {
        let queue = SpscQueue::new();
        for index in 0..QUEUE_CAPACITY as u16 {
            assert!(queue.push(EPOCH, key(index)), "push {index}");
        }
        assert!(
            !queue.push(EPOCH, key(u16::MAX)),
            "queue must stop at capacity"
        );
        let mut out = Vec::with_capacity(QUEUE_CAPACITY + 8);
        assert_eq!(queue.drain(EPOCH, &mut out), QUEUE_CAPACITY);
        for (index, event) in out.iter().enumerate() {
            assert_eq!(*event, key(index as u16));
        }
        assert_eq!(queue.drain(EPOCH, &mut out), 0);
    }

    #[test]
    fn drain_respects_the_output_capacity_without_reallocating() {
        let queue = SpscQueue::new();
        for index in 0..4 {
            assert!(queue.push(EPOCH, key(index)));
        }
        let mut out = Vec::with_capacity(2);
        assert_eq!(queue.drain(EPOCH, &mut out), 2);
        assert_eq!(out.capacity(), 2);
        assert_eq!(out, [key(0), key(1)]);
        out.clear();
        assert_eq!(queue.drain(EPOCH, &mut out), 2);
        assert_eq!(out, [key(2), key(3)]);
        let mut empty = Vec::new();
        assert_eq!(queue.drain(EPOCH, &mut empty), 0);
    }

    #[test]
    fn clear_discards_pending_events() {
        let queue = SpscQueue::new();
        assert!(queue.push(EPOCH, key(1)));
        assert!(queue.push(EPOCH, key(2)));
        queue.clear();
        let mut out = Vec::with_capacity(4);
        assert_eq!(queue.drain(EPOCH, &mut out), 0);
        assert!(queue.push(EPOCH, key(3)));
        assert_eq!(queue.drain(EPOCH, &mut out), 1);
        assert_eq!(out, [key(3)]);
    }

    #[test]
    fn subscribe_starts_with_an_empty_queue() {
        let _guard = super::super::TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = super::super::release(super::super::ReleaseTrigger::UiClose);
        let subscription = subscribe().expect("subscribe");
        let old_epoch = subscription.epoch;
        drop(subscription);
        // Simulate an in-flight producer from the previous UI epoch publishing after the drop.
        assert!(QUEUE.push(old_epoch, key(9)));
        let mut next = subscribe().expect("resubscribe");
        let mut out = Vec::with_capacity(4);
        assert_eq!(next.drain(&mut out), 0);
        drop(next);
    }

    #[test]
    fn preempted_producer_cannot_leak_an_event_into_a_new_subscription() {
        let _guard = super::super::TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = super::super::release(super::super::ReleaseTrigger::UiClose);
        let subscription = subscribe().expect("subscribe");
        capture().expect("capture");
        let event_producer = producer().expect("producer");
        let stale_state = super::super::STATE.load(Ordering::Acquire);
        drop(subscription);

        let mut next = subscribe().expect("resubscribe");
        let dropped_before = dropped_events();
        assert_eq!(
            event_producer.route(stale_state, key(9)),
            Forwarding::Nobody
        );
        assert_eq!(dropped_events(), dropped_before + 1);
        let mut out = Vec::with_capacity(4);
        assert_eq!(next.drain(&mut out), 0);

        capture().expect("capture");
        let current_state = super::super::STATE.load(Ordering::Acquire);
        assert_eq!(
            event_producer.route(current_state, key(1)),
            Forwarding::UiSink
        );
        assert_eq!(next.drain(&mut out), 1);
        assert_eq!(out, [key(1)]);
        drop(event_producer);
        drop(next);
    }

    #[test]
    fn drain_skips_stale_epoch_events_and_reclaims_capacity() {
        let queue = SpscQueue::new();
        assert!(queue.push(EPOCH, key(1)));
        assert!(queue.push(EPOCH + 1, key(2)));
        let mut out = Vec::with_capacity(2);
        assert_eq!(queue.drain(EPOCH + 1, &mut out), 1);
        assert_eq!(out, [key(2)]);
        assert!(!queue.is_full());
    }
}
