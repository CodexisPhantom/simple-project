//! Input forwarding decision and the bounded SPSC queue drained by the UI backend
//! (game-adapter.md §15, ui.md §7).
//!
//! While captured, the game sees only the "up" state, and input events go to the single UI sink
//! through a bounded lock-free queue. The producer role is the single-owner [`EventProducer`]
//! handle and the consumer role is the unique [`Subscription`]. Both handles are `Send` but not
//! `Sync`, and the queue protocol admits exactly one of each; a full queue drops its oldest event
//! and counts it rather than blocking the game thread.

use std::cell::Cell;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use sixm_game_api::InputEvent;

use super::{
    CAPTURED_BIT, FLAGS_MASK, SINK_ATTACHED_BIT, SINK_CLOSING_BIT, STATE, bump_ui_epoch,
    released_state, ui_epoch,
};
use crate::error::{Error, Result};
use crate::event_queue::EventQueue;
pub use crate::event_queue::QUEUE_CAPACITY;

/// Where an input event goes under the current capture state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Forwarding {
    /// Not captured: the game keeps input.
    Game,
    /// Captured with a live UI sink: input goes to the UI queue.
    UiSink,
    /// Captured but no sink can take the event (no subscriber, or a stale UI epoch): the game is
    /// still blocked and the event is dropped.
    Nobody,
}

static QUEUE: EventQueue = EventQueue::new();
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
            if was_captured {
                super::window::restore_pointer();
            }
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
    /// is [`Forwarding::UiSink`]. A dropped captured event increments [`dropped_events`], which with a
    /// full queue is the oldest one.
    pub fn forward(&self, event: InputEvent) -> Forwarding {
        self.route(STATE.load(Ordering::Acquire), event)
    }

    fn route(&self, state: u64, event: InputEvent) -> Forwarding {
        route(state, event)
    }
}

/// The events of the game's window, from the message detour. Only the thread of that window
/// dispatches them, and no other producer is alive: [`install`](super::install) claimed the one
/// there is.
pub(super) fn forward_from_window(event: InputEvent) {
    route(STATE.load(Ordering::Acquire), event);
}

fn route(state: u64, event: InputEvent) -> Forwarding {
    match decide(state) {
        Forwarding::Game => Forwarding::Game,
        Forwarding::Nobody => {
            DROPPED_EVENTS.fetch_add(1, Ordering::Relaxed);
            Forwarding::Nobody
        }
        Forwarding::UiSink => {
            let epoch = ui_epoch(state);
            if QUEUE.push(epoch, event) {
                DROPPED_EVENTS.fetch_add(1, Ordering::Relaxed);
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

fn decide(state: u64) -> Forwarding {
    if state & CAPTURED_BIT == 0 {
        Forwarding::Game
    } else if state & SINK_ATTACHED_BIT == 0 {
        Forwarding::Nobody
    } else {
        Forwarding::UiSink
    }
}

/// The current forwarding decision for an input event.
pub fn forwarding() -> Forwarding {
    decide(STATE.load(Ordering::Acquire))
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
    use super::{Forwarding, QUEUE, dropped_events, producer, subscribe};

    fn key(index: u16) -> InputEvent {
        InputEvent::KeyDown(Key(index))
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
        assert!(!QUEUE.push(old_epoch, key(9)));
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
}
