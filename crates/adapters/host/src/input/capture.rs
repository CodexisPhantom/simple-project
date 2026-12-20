//! Input forwarding decision and the bounded SPSC queue drained by the UI backend
//! (game-adapter.md §15, ui.md §7).
//!
//! While captured, the game sees only the "up" state, and input events go to the single UI sink
//! through a bounded lock-free queue. The producer is the input hook path; the consumer is the UI
//! backend via the one [`Subscription`]. A full queue drops the newest event and counts it rather
//! than blocking the game thread.

use std::cell::UnsafeCell;
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use sixm_game_api::InputEvent;

use super::captured;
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
    /// Captured but no sink can take the event (no subscriber or a full queue): the game is still
    /// blocked and the event is dropped.
    Nobody,
}

struct SpscQueue {
    // SAFETY invariant: `head` is written only by the single consumer and `tail` only by the
    // single producer; a slot is written before `tail` is published with Release and read after
    // `tail` is observed with Acquire. `InputEvent` is `Copy`, so the consumer can leave the slot
    // contents in place until `head` advances.
    slots: [UnsafeCell<MaybeUninit<InputEvent>>; QUEUE_CAPACITY],
    head: AtomicUsize,
    tail: AtomicUsize,
}

// SAFETY: access to each slot is synchronized by the head/tail acquire-release protocol above,
// and only one producer and one consumer touch the queue.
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

    /// Push one event; returns `false` when the queue is full.
    fn push(&self, event: InputEvent) -> bool {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        if tail.wrapping_sub(head) >= QUEUE_CAPACITY {
            return false;
        }
        let index = tail & (QUEUE_CAPACITY - 1);
        // SAFETY: `tail - head < QUEUE_CAPACITY` means this slot is free; the single producer is
        // the only writer and publishes it with the Release store to `tail` below.
        unsafe {
            (*self.slots[index].get()).write(event);
        }
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        true
    }

    /// Drain at most `out.capacity() - out.len()` events into `out` without reallocating it.
    fn drain(&self, out: &mut Vec<InputEvent>) -> usize {
        let room = out.capacity().saturating_sub(out.len());
        let mut head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        let mut copied = 0usize;
        while copied < room && head != tail {
            let index = head & (QUEUE_CAPACITY - 1);
            // SAFETY: `head != tail` means the producer published this slot with Release; the
            // single consumer reads it and does not free anything because `InputEvent` is `Copy`.
            let event = unsafe { (*self.slots[index].get()).assume_init() };
            out.push(event);
            head = head.wrapping_add(1);
            copied += 1;
        }
        if copied > 0 {
            self.head.store(head, Ordering::Release);
        }
        copied
    }
}

static QUEUE: SpscQueue = SpscQueue::new();
static SINK_ATTACHED: AtomicBool = AtomicBool::new(false);
static DROPPED_EVENTS: AtomicU64 = AtomicU64::new(0);

/// Subscribe the single UI backend that drains the event queue.
///
/// Dropping the returned [`Subscription`] while input is captured is a UI-side fault: it clears
/// capture with the [`UiClose`](super::ReleaseTrigger::UiClose) trigger so the game gets input
/// back on the next poll (one frame at most).
pub fn subscribe() -> Result<Subscription> {
    if SINK_ATTACHED.swap(true, Ordering::AcqRel) {
        return Err(Error::Unavailable("input UI sink already subscribed"));
    }
    Ok(Subscription)
}

/// The single consumer handle of the input event queue.
pub struct Subscription;

impl Subscription {
    /// Appends at most `out.capacity() - out.len()` pending events to `out`, without clearing its
    /// existing contents or reallocating, and returns the number appended.
    pub fn drain(&self, out: &mut Vec<InputEvent>) -> usize {
        QUEUE.drain(out)
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        SINK_ATTACHED.store(false, Ordering::Release);
        if captured() {
            let _ = super::release(super::ReleaseTrigger::UiClose);
        }
    }
}

/// Whether a UI sink is currently subscribed.
pub fn sink_attached() -> bool {
    SINK_ATTACHED.load(Ordering::Acquire)
}

/// The current forwarding decision for an input event.
pub fn forwarding() -> Forwarding {
    if !captured() {
        Forwarding::Game
    } else if !sink_attached() || QUEUE.is_full() {
        Forwarding::Nobody
    } else {
        Forwarding::UiSink
    }
}

/// Route one event according to [`forwarding`], pushing it to the UI queue when the decision is
/// [`Forwarding::UiSink`]. A dropped captured event increments [`dropped_events`].
pub fn forward(event: InputEvent) -> Forwarding {
    match forwarding() {
        Forwarding::Game => Forwarding::Game,
        Forwarding::Nobody => {
            DROPPED_EVENTS.fetch_add(1, Ordering::Relaxed);
            Forwarding::Nobody
        }
        Forwarding::UiSink => {
            if QUEUE.push(event) {
                Forwarding::UiSink
            } else {
                DROPPED_EVENTS.fetch_add(1, Ordering::Relaxed);
                Forwarding::Nobody
            }
        }
    }
}

/// Number of captured events dropped because the queue was full or no sink was attached.
pub fn dropped_events() -> u64 {
    DROPPED_EVENTS.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use sixm_game_api::{InputEvent, Key};

    use super::{QUEUE_CAPACITY, SpscQueue};

    fn key(index: u16) -> InputEvent {
        InputEvent::KeyDown(Key(index))
    }

    #[test]
    fn queue_is_bounded_and_preserves_order() {
        let queue = SpscQueue::new();
        for index in 0..QUEUE_CAPACITY as u16 {
            assert!(queue.push(key(index)), "push {index}");
        }
        assert!(!queue.push(key(u16::MAX)), "queue must stop at capacity");
        let mut out = Vec::with_capacity(QUEUE_CAPACITY + 8);
        assert_eq!(queue.drain(&mut out), QUEUE_CAPACITY);
        for (index, event) in out.iter().enumerate() {
            assert_eq!(*event, key(index as u16));
        }
        assert_eq!(queue.drain(&mut out), 0);
    }

    #[test]
    fn drain_respects_the_output_capacity_without_reallocating() {
        let queue = SpscQueue::new();
        for index in 0..4 {
            assert!(queue.push(key(index)));
        }
        let mut out = Vec::with_capacity(2);
        assert_eq!(queue.drain(&mut out), 2);
        assert_eq!(out.capacity(), 2);
        assert_eq!(out, [key(0), key(1)]);
        out.clear();
        assert_eq!(queue.drain(&mut out), 2);
        assert_eq!(out, [key(2), key(3)]);
        let mut empty = Vec::new();
        assert_eq!(queue.drain(&mut empty), 0);
    }
}
