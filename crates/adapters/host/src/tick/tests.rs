//! Visits of a made-up game, whose context is a number: below zero it asks for the id.

use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use sixm_telemetry::{Clock, MonotonicUs};

use super::{Carrier, ElectionConfig, TickReader, TickSink, TickSlot, TickStats, Ticker, Watch};
use crate::error::Error;

/// What the game says when it is asked, and how often it was.
#[derive(Default)]
struct Game {
    frame: AtomicI64,
    thread: AtomicI64,
    asked: AtomicU32,
    now: AtomicI64,
}

struct Native(Arc<Game>);

impl Carrier for Native {
    unsafe fn is_id_probe(&self, context: *mut ()) -> bool {
        // SAFETY: the tests give a number.
        unsafe { *context.cast::<i32>() < 0 }
    }

    unsafe fn frame(&self) -> i64 {
        self.0.asked.fetch_add(1, Ordering::Relaxed);
        self.0.frame.load(Ordering::Relaxed)
    }

    unsafe fn thread(&self) -> i64 {
        self.0.asked.fetch_add(1, Ordering::Relaxed);
        self.0.thread.load(Ordering::Relaxed)
    }
}

struct FakeClock(Arc<Game>);

impl Clock for FakeClock {
    fn monotonic_us(&self) -> MonotonicUs {
        MonotonicUs(self.0.now.load(Ordering::Relaxed))
    }

    fn unix_ms(&self) -> i64 {
        0
    }
}

struct Sink<F>(F);

impl<F: FnMut(TickStats) + Send> TickSink for Sink<F> {
    unsafe fn on_tick(&mut self, tick: TickStats) {
        (self.0)(tick);
    }
}

/// A game whose thread 5 is elected in the first frame.
fn start(slot: &TickSlot, sink: impl FnMut(TickStats) + Send + 'static) -> (Arc<Game>, TickReader) {
    let game = Arc::new(Game::default());
    game.thread.store(5, Ordering::Relaxed);
    let config = ElectionConfig {
        elect_frames: 0,
        lost_frames: 90,
    };
    let ticker = Ticker::new(
        Box::new(Native(Arc::clone(&game))),
        config,
        Box::new(Sink(sink)),
        Arc::new(FakeClock(Arc::clone(&game))),
    );
    let reader = ticker.reader();
    slot.start(ticker).expect("free");
    (game, reader)
}

fn visit(slot: &TickSlot, argc: i32) {
    let mut argc = argc;
    // SAFETY: the context of the made-up game.
    unsafe { slot.visit((&raw mut argc).cast()) };
}

#[test]
fn second_carrier_call_in_the_same_frame_does_not_tick() {
    let slot = TickSlot::new();
    let ticks = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&ticks);
    let (game, _) = start(&slot, move |tick| {
        seen.lock().expect("a list").push(tick.frame);
    });
    for frame in [1, 1, 1, 2, 2, 7] {
        game.frame.store(frame, Ordering::Relaxed);
        visit(&slot, 0);
    }
    assert_eq!(*ticks.lock().expect("a list"), [1, 2, 7]);
}

#[test]
fn another_thread_has_no_tick_and_does_not_use_up_the_frame() {
    let slot = TickSlot::new();
    let (game, reader) = start(&slot, |_| {});
    visit(&slot, 0);
    game.frame.store(1, Ordering::Relaxed);
    for thread in [9, 5] {
        game.thread.store(thread, Ordering::Relaxed);
        visit(&slot, 0);
        let expected = if thread == 5 { 2 } else { 1 };
        assert_eq!(reader.stats().ticks, expected, "thread {thread}");
    }
}

/// The game finds out which native it has by calling it with a negative count. What it hears must
/// not depend on us.
#[test]
fn id_probe_context_calls_the_original_untouched() {
    let slot = TickSlot::new();
    let (game, reader) = start(&slot, |_| {});
    visit(&slot, -1);
    assert_eq!(game.asked.load(Ordering::Relaxed), 0, "nothing is called");
    assert_eq!(reader.stats(), TickStats::default());
}

#[test]
fn nested_call_falls_through_to_the_original() {
    static SLOT: TickSlot = TickSlot::new();
    let (_, reader) = start(&SLOT, |_| visit(&SLOT, 0));
    visit(&SLOT, 0);
    assert_eq!(reader.stats().ticks, 1);
}

#[test]
fn a_visit_during_the_tick_of_another_thread_does_not_wait() {
    static SLOT: TickSlot = TickSlot::new();
    static ENDED: OnceLock<bool> = OnceLock::new();
    let (_, reader) = start(&SLOT, |_| {
        let other = std::thread::spawn(|| visit(&SLOT, 0));
        let _ = ENDED.set(other.join().is_ok());
    });
    visit(&SLOT, 0);
    assert_eq!(ENDED.get(), Some(&true));
    assert_eq!(reader.stats().ticks, 1);
}

#[test]
fn the_numbers_of_a_tick_can_be_read_elsewhere() {
    let slot = TickSlot::new();
    let clock: Arc<OnceLock<Arc<Game>>> = Arc::default();
    let inside = Arc::clone(&clock);
    let (game, reader) = start(&slot, move |_| {
        let game = inside.get().expect("set below");
        game.now.fetch_add(120, Ordering::Relaxed);
    });
    let _ = clock.set(Arc::clone(&game));
    game.frame.store(44, Ordering::Relaxed);
    visit(&slot, 0);
    let expected = TickStats {
        frame: 44,
        thread: 5,
        elected: true,
        ticks: 1,
        spent: Duration::from_micros(120),
    };
    assert_eq!(reader.stats(), expected);
    // 90 frames later the thread is lost, and everybody can see that there are no ticks.
    game.thread.store(0, Ordering::Relaxed);
    game.frame.store(134, Ordering::Relaxed);
    visit(&slot, 0);
    assert!(!reader.stats().elected);
    assert_eq!(reader.stats().thread, 0);
}

#[test]
fn a_slot_takes_one_ticker_and_does_nothing_before() {
    let slot = TickSlot::new();
    visit(&slot, 0);
    let _ = start(&slot, |_| {});
    let game = Arc::new(Game::default());
    let config = ElectionConfig {
        elect_frames: 60,
        lost_frames: 90,
    };
    let clock = Arc::new(FakeClock(Arc::clone(&game)));
    let second = Ticker::new(
        Box::new(Native(game)),
        config,
        Box::new(Sink(|_| {})),
        clock,
    );
    assert!(slot.start(second).is_err());
}

#[test]
fn a_carrier_that_stops_is_silent_until_the_next_frame() {
    let slot = TickSlot::new();
    let (game, reader) = start(&slot, |_| {});
    let mut watch = Watch::new(&reader, MonotonicUs(0));
    let mut check = |frame, at| {
        game.frame.store(frame, Ordering::Relaxed);
        visit(&slot, 0);
        watch.check(MonotonicUs(at))
    };
    assert!(check(1, 1_000_000).is_ok());
    assert!(check(1, 2_999_999).is_ok());
    for at in [3_000_000, 4_000_000] {
        let error = check(1, at).expect_err("two seconds");
        assert!(matches!(error, Error::CarrierSilent), "{error}");
    }
    assert!(check(2, 5_000_000).is_ok());
    assert!(check(2, 6_999_999).is_ok());
}
