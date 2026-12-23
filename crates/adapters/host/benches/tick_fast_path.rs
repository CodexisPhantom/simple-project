//! Criterion benchmark of a call of the carrier that is no tick (performance.md, B7: at most 1 µs).
//!
//! Run with `cargo bench -p sixm-host --bench tick_fast_path`. The scripts of the game call the carrier
//! many times per frame, and all but one of these calls end here. The two natives that are asked are
//! made up, so their time comes on top in the game.

use std::hint::black_box;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use sixm_host::tick::{Carrier, ElectionConfig, FrameCost, TickSink, TickSlot, TickStats, Ticker};
use sixm_telemetry::SystemClock;
use sixm_telemetry::metrics::Registry;

/// Where the made-up game is: the frame and the script thread.
static FRAME: AtomicI64 = AtomicI64::new(0);
static THREAD: AtomicI64 = AtomicI64::new(5);

struct Native;

impl Carrier for Native {
    unsafe fn is_id_probe(&self, context: *mut ()) -> bool {
        // SAFETY: the context of the made-up game is a number.
        unsafe { *context.cast::<i32>() < 0 }
    }

    unsafe fn frame(&self) -> i64 {
        FRAME.load(Ordering::Relaxed)
    }

    unsafe fn thread(&self) -> i64 {
        THREAD.load(Ordering::Relaxed)
    }
}

struct Nothing;

impl TickSink for Nothing {
    unsafe fn on_tick(&mut self, _: TickStats) {}
}

fn tick_fast_path(criterion: &mut Criterion) {
    let slot = TickSlot::new();
    let config = ElectionConfig {
        elect_frames: 0,
        lost_frames: 90,
    };
    let clock = Arc::new(SystemClock);
    let ticker = Ticker::new(Box::new(Native), config, Box::new(Nothing), clock);
    slot.start(ticker).expect("free");
    let mut argc = 0_i32;
    let context = (&raw mut argc).cast();
    // SAFETY: the context of the made-up game. This elects thread 5 and ticks in frame 0.
    unsafe { slot.visit(context) };

    let mut group = criterion.benchmark_group("tick_fast_path");
    group.bench_function("after_the_tick", |bencher| {
        // SAFETY: as above.
        bencher.iter(|| unsafe { slot.visit(black_box(context)) });
    });
    FRAME.store(1, Ordering::Relaxed);
    THREAD.store(9, Ordering::Relaxed);
    group.bench_function("other_thread", |bencher| {
        // SAFETY: as above.
        bencher.iter(|| unsafe { slot.visit(black_box(context)) });
    });
    let clock = Arc::new(SystemClock);
    let cost = FrameCost::register(&Registry::new(), clock.clone()).expect("new");
    let slot = TickSlot::new();
    let ticker = Ticker::new(Box::new(Native), config, Box::new(Nothing), clock);
    slot.start(ticker.measured(Arc::new(cost))).expect("free");
    // SAFETY: as above.
    unsafe { slot.visit(context) };
    group.bench_function("measured", |bencher| {
        // SAFETY: as above.
        bencher.iter(|| unsafe { slot.visit(black_box(context)) });
    });
    group.finish();
}

criterion_group! {
    name = benches;
    config = Criterion::default().measurement_time(Duration::from_secs(2));
    targets = tick_fast_path
}
criterion_main!(benches);
