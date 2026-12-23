//! The bounded queue of input events between the thread that sees them and the UI (game-adapter.md §15).
//!
//! Neither end waits. When the UI does not keep up the oldest event goes, because a key that was let go
//! must arrive however late it is.

use std::sync::atomic::{AtomicU64, Ordering};

use sixm_game_api::{InputEvent, Key, MouseButton};

/// Capacity of the bounded event queue.
pub const QUEUE_CAPACITY: usize = 256;

/// One producer and one consumer. The counters only grow, and the place of an event is its number
/// modulo the capacity.
pub(crate) struct EventQueue {
    slots: [[AtomicU64; 2]; QUEUE_CAPACITY],
    /// The oldest event. Both ends move it, so whoever does owns that event.
    head: AtomicU64,
    /// Where the next event goes. Only the producer moves it.
    tail: AtomicU64,
}

impl EventQueue {
    pub const fn new() -> Self {
        Self {
            slots: [const { [const { AtomicU64::new(0) }; 2] }; QUEUE_CAPACITY],
            head: AtomicU64::new(0),
            tail: AtomicU64::new(0),
        }
    }

    fn slot(&self, number: u64) -> &[AtomicU64; 2] {
        &self.slots[(number % QUEUE_CAPACITY as u64) as usize]
    }

    /// Takes event `head` away from the other end. What was read of it before is whole then, because the
    /// producer writes over a slot only after its event was taken.
    fn take(&self, head: u64) -> bool {
        self.head
            .compare_exchange(head, head + 1, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// Adds an event of the UI `epoch`. Whether the oldest one had to go for it.
    ///
    /// Only one thread at a time may push.
    pub fn push(&self, epoch: u32, event: InputEvent) -> bool {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        // If the UI takes it meanwhile there is room as well.
        let is_dropped = tail - head >= QUEUE_CAPACITY as u64 && self.take(head);
        for (word, value) in self.slot(tail).iter().zip(to_words(epoch, event)) {
            word.store(value, Ordering::Relaxed);
        }
        self.tail.store(tail + 1, Ordering::Release);
        is_dropped
    }

    /// Appends events of `epoch` to `out` as long as it has room without growing, and returns how many.
    /// Those of an older UI are thrown away.
    pub fn drain(&self, epoch: u32, out: &mut Vec<InputEvent>) -> usize {
        let before = out.len();
        while out.len() < out.capacity() {
            let head = self.head.load(Ordering::Acquire);
            if head >= self.tail.load(Ordering::Acquire) {
                break;
            }
            let words = self.slot(head).each_ref();
            let words = words.map(|word| word.load(Ordering::Relaxed));
            if !self.take(head) {
                continue;
            }
            match from_words(words) {
                Some((of, event)) if of == epoch => out.push(event),
                _ => {}
            }
        }
        out.len() - before
    }

    /// Throws away all events.
    pub fn clear(&self) {
        let tail = self.tail.load(Ordering::Acquire);
        self.head.fetch_max(tail, Ordering::AcqRel);
    }
}

const BUTTONS: [MouseButton; 5] = [
    MouseButton::Left,
    MouseButton::Right,
    MouseButton::Middle,
    MouseButton::Back,
    MouseButton::Forward,
];

/// The epoch, the kind and a code of 16 bits, then two numbers of 32 bits.
fn to_words(epoch: u32, event: InputEvent) -> [u64; 2] {
    let button = |button| BUTTONS.iter().position(|it| *it == button).unwrap_or(0) as u16;
    let (kind, code, x, y) = match event {
        InputEvent::KeyDown(Key(key)) => (0, key, 0, 0),
        InputEvent::KeyUp(Key(key)) => (1, key, 0, 0),
        InputEvent::MouseButtonDown(it) => (2, button(it), 0, 0),
        InputEvent::MouseButtonUp(it) => (3, button(it), 0, 0),
        InputEvent::MouseMove { dx, dy } => (4, 0, dx, dy),
        InputEvent::MouseWheel { delta } => (5, 0, delta, 0),
    };
    let pair = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
    [
        pair(epoch, kind << 16 | u32::from(code)),
        pair(x.cast_unsigned(), y.cast_unsigned()),
    ]
}

fn from_words([head, numbers]: [u64; 2]) -> Option<(u32, InputEvent)> {
    let split = |word: u64| ((word >> 32) as u32, word as u32);
    let (epoch, what) = split(head);
    let (x, y) = split(numbers);
    let (x, y) = (x.cast_signed(), y.cast_signed());
    let code = what as u16;
    let button = || BUTTONS.get(usize::from(code)).copied();
    let event = match what >> 16 {
        0 => InputEvent::KeyDown(Key(code)),
        1 => InputEvent::KeyUp(Key(code)),
        2 => InputEvent::MouseButtonDown(button()?),
        3 => InputEvent::MouseButtonUp(button()?),
        4 => InputEvent::MouseMove { dx: x, dy: y },
        5 => InputEvent::MouseWheel { delta: x },
        _ => return None,
    };
    Some((epoch, event))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;

    const EPOCH: u32 = 7;

    fn key(code: u16) -> InputEvent {
        InputEvent::KeyDown(Key(code))
    }

    #[test]
    fn events_are_ordered_as_captured() {
        let queue = EventQueue::new();
        let mut events = vec![
            key(0),
            InputEvent::KeyUp(Key(u16::MAX)),
            InputEvent::MouseMove {
                dx: i32::MIN,
                dy: -1,
            },
            InputEvent::MouseMove {
                dx: 1,
                dy: i32::MAX,
            },
            InputEvent::MouseWheel { delta: -3 },
        ];
        events.extend(BUTTONS.map(InputEvent::MouseButtonDown));
        events.extend(BUTTONS.map(InputEvent::MouseButtonUp));
        for event in &events {
            assert!(!queue.push(EPOCH, *event));
        }
        let mut out = Vec::with_capacity(events.len());
        queue.drain(EPOCH, &mut out);
        assert_eq!(out, events);
    }

    #[test]
    fn drain_returns_the_number_copied() {
        let queue = EventQueue::new();
        (0..4).for_each(|code| assert!(!queue.push(EPOCH, key(code))));
        let mut out = Vec::with_capacity(3);
        out.push(key(9));
        assert_eq!(queue.drain(EPOCH, &mut out), 2);
        assert_eq!(
            (out.capacity(), &out[..]),
            (3, &[key(9), key(0), key(1)][..])
        );
        assert_eq!(queue.drain(EPOCH, &mut out), 0);
        out.clear();
        assert_eq!(queue.drain(EPOCH, &mut out), 2);
        assert_eq!(out, [key(2), key(3)]);
    }

    #[test]
    fn queue_is_bounded_and_drops_oldest_with_a_counter() {
        let queue = EventQueue::new();
        let all = QUEUE_CAPACITY as u16 + 3;
        let dropped = (0..all).filter(|code| queue.push(EPOCH, key(*code)));
        assert_eq!(dropped.count(), 3);
        let mut out = Vec::with_capacity(2 * QUEUE_CAPACITY);
        assert_eq!(queue.drain(EPOCH, &mut out), QUEUE_CAPACITY);
        assert_eq!((out[0], out[QUEUE_CAPACITY - 1]), (key(3), key(all - 1)));
    }

    #[test]
    fn the_events_of_an_older_ui_are_thrown_away() {
        let queue = EventQueue::new();
        queue.push(EPOCH, key(1));
        queue.push(EPOCH + 1, key(2));
        let mut out = Vec::with_capacity(2);
        assert_eq!(queue.drain(EPOCH + 1, &mut out), 1);
        assert_eq!(out, [key(2)]);
        queue.push(EPOCH, key(3));
        queue.clear();
        assert_eq!(queue.drain(EPOCH, &mut out), 0);
    }

    #[test]
    fn a_slow_ui_gets_whole_events_in_their_order() {
        const EVENTS: i32 = 200_000;
        let (queue, is_over) = (EventQueue::new(), AtomicBool::new(false));
        let (mut dropped, mut got) = (0, Vec::new());
        std::thread::scope(|scope| {
            let producer = scope.spawn(|| {
                let events = (0..EVENTS).map(|n| InputEvent::MouseMove { dx: n, dy: !n });
                let dropped = events.filter(|event| queue.push(EPOCH, *event)).count();
                is_over.store(true, Ordering::Release);
                dropped
            });
            loop {
                let was_over = is_over.load(Ordering::Acquire);
                let mut out = Vec::with_capacity(16);
                if queue.drain(EPOCH, &mut out) == 0 && was_over {
                    break;
                }
                got.extend(out);
            }
            dropped = producer.join().expect("no panic");
        });
        let numbers: Vec<i32> = got
            .iter()
            .map(|event| match *event {
                InputEvent::MouseMove { dx, dy } if dy == !dx => dx,
                other => panic!("{other:?} is of two events"),
            })
            .collect();
        assert!(numbers.is_sorted_by(|a, b| a < b));
        assert_eq!(numbers.len() + dropped, EVENTS as usize);
    }

    /// The code that runs in the calls of the game.
    #[test]
    fn detour_body_takes_no_lock() {
        for source in [
            include_str!("input.rs"),
            include_str!("input/capture.rs"),
            include_str!("event_queue.rs"),
        ] {
            let code = source.split("#[cfg(test)]").next().unwrap_or(source);
            assert!(code.len() > 1_000);
            for lock in ["Mutex", "RwLock", "Condvar", ".lock()"] {
                assert!(!code.contains(lock), "{lock}");
            }
        }
    }
}
