//! The [`Input`] of the core, over the hook.

use std::sync::{Mutex, PoisonError};

use sixm_game_api::{Error, Input, InputEvent, Key, Result};

use super::{Subscription, subscribe};

/// The input of the running game. While it holds the input it is the one UI that gets the events.
#[derive(Default)]
pub struct HookedInput(Mutex<Option<Subscription>>);

impl HookedInput {
    fn sink(&self) -> std::sync::MutexGuard<'_, Option<Subscription>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Input for HookedInput {
    fn capture(&self) -> Result<()> {
        // The game would go on reading the keys.
        if !super::installed() {
            return Err(Error::NotReady("the input hook"));
        }
        let mut sink = self.sink();
        if sink.is_none() {
            let new = subscribe().map_err(|_| Error::NotReady("the input, which a UI has"))?;
            *sink = Some(new);
        }
        super::capture().map_err(|_| Error::NotReady("the input"))
    }

    fn release(&self) -> Result<()> {
        // Without its UI there is no capture, whoever began it.
        *self.sink() = None;
        Ok(())
    }

    fn captured(&self) -> bool {
        super::captured()
    }

    fn is_down(&self, key: Key) -> bool {
        // The high bit, through the trampoline: the game itself is told that nothing is held.
        super::poll_real_async_key_state(i32::from(key.0)) < 0
    }

    fn drain(&self, out: &mut Vec<InputEvent>) -> usize {
        self.sink().as_mut().map_or(0, |sink| sink.drain(out))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::super::{INSTALLED, ReleaseTrigger, TEST_LOCK, producer, release};
    use super::*;

    #[test]
    fn the_core_gets_the_events_only_while_it_holds_the_input() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let was_installed = INSTALLED.swap(false, Ordering::AcqRel);
        let input = HookedInput::default();
        assert_eq!(input.capture(), Err(Error::NotReady("the input hook")));
        INSTALLED.store(true, Ordering::Release);

        let events = producer().expect("free");
        let mut out = Vec::with_capacity(4);
        for _ in 0..10 {
            events.forward(InputEvent::KeyDown(Key(1)));
            assert_eq!(input.drain(&mut out), 0);
            input.capture().expect("free");
            input.capture().expect("held already");
            assert!(input.captured());
            events.forward(InputEvent::KeyDown(Key(2)));
            assert_eq!(input.drain(&mut out), 1);
            assert_eq!(out.pop(), Some(InputEvent::KeyDown(Key(2))));
            input.release().expect("never fails");
            input.release().expect("never fails");
            assert!(!input.captured());
        }

        // Another reason to give it back does not stand in the way of the next time.
        input.capture().expect("free");
        release(ReleaseTrigger::ConnectionLoss).expect("never fails");
        assert!(!input.captured());
        input.capture().expect("its own");
        drop(input);
        assert!(!super::super::captured());
        INSTALLED.store(was_installed, Ordering::Release);
    }
}
