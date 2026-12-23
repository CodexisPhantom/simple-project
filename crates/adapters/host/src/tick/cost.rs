//! What SixM costs the game in a frame (observability.md §5.2, performance.md B1 and B2): the time in
//! the two places where the game calls us, and nothing put together from parts.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use sixm_telemetry::Clock;
use sixm_telemetry::metrics::{Histogram, PER_FRAME_BOUNDS_US, Registry, names};

use crate::error::Result;

/// What SixM may take of a frame (performance.md B1).
const BUDGET: Duration = Duration::from_millis(1);
/// Around the 1,000 ns a call of the carrier may take.
const CARRIER_BOUNDS_NS: &[u64] = &[
    50, 100, 200, 300, 400, 500, 750, 1_000, 2_000, 5_000, 10_000, 100_000,
];
/// Around the 50 µs a present may take.
const PRESENT_BOUNDS_US: &[u64] = &[5, 10, 20, 30, 40, 50, 75, 100, 250, 1_000];

/// The brackets around the carrier and the present, and the sum of both for each frame of the game.
pub struct FrameCost {
    clock: Arc<dyn Clock>,
    frame: Histogram,
    tick: Histogram,
    carrier: Histogram,
    present: Histogram,
    /// Of the frame that is not over. The present may be on another thread than the scripts.
    spent_ns: AtomicU64,
}

impl FrameCost {
    /// Adds the four histograms to `registry`.
    pub fn register(registry: &Registry, clock: Arc<dyn Clock>) -> Result<Self> {
        Ok(Self {
            clock,
            frame: registry.histogram(names::CLIENT_FRAME_COST_US, PER_FRAME_BOUNDS_US)?,
            tick: registry.histogram(names::CLIENT_TICK_COST_US, PER_FRAME_BOUNDS_US)?,
            carrier: registry.histogram(names::CLIENT_CARRIER_COST_NS, CARRIER_BOUNDS_NS)?,
            present: registry.histogram(names::CLIENT_PRESENT_COST_US, PRESENT_BOUNDS_US)?,
            spent_ns: AtomicU64::new(0),
        })
    }

    /// Our part of one present. The present of the game itself does not belong into `body`.
    pub fn present<R>(&self, body: impl FnOnce() -> R) -> R {
        let bracket = self.begin();
        let result = body();
        self.present.record(bracket.end() / 1_000);
        result
    }

    pub(super) fn begin(&self) -> Bracket<'_> {
        Bracket {
            cost: self,
            began: self.clock.monotonic_ns(),
        }
    }

    /// The game is in another frame than at the last visit.
    pub(super) fn end_frame(&self) {
        let spent = self.spent_ns.swap(0, Ordering::Relaxed);
        if spent > 0 {
            self.frame.record(spent / 1_000);
        }
    }
}

impl sixm_game_api::Frame for FrameCost {
    fn presented(&self) -> u64 {
        self.present.count()
    }

    fn budget_left(&self) -> Duration {
        BUDGET.saturating_sub(Duration::from_nanos(self.spent_ns.load(Ordering::Relaxed)))
    }
}

/// The time from one place in the code to another.
pub(super) struct Bracket<'a> {
    cost: &'a FrameCost,
    began: i64,
}

impl Bracket<'_> {
    fn end(self) -> u64 {
        let spent = self.cost.clock.monotonic_ns().saturating_sub(self.began);
        let spent = u64::try_from(spent).unwrap_or(0);
        self.cost.spent_ns.fetch_add(spent, Ordering::Relaxed);
        spent
    }

    /// The end of a visit, of which `tick_ns` were the tick. The rest is what every call costs.
    pub(super) fn end_visit(self, tick_ns: Option<u64>) {
        let cost = self.cost;
        let spent = self.end();
        cost.carrier
            .record(spent.saturating_sub(tick_ns.unwrap_or(0)));
        if let Some(tick_ns) = tick_ns {
            cost.tick.record(tick_ns / 1_000);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicI64, AtomicU32};

    use sixm_game_api::Frame;
    use sixm_telemetry::metrics::{HistogramSnapshot, Sample, Window, export};
    use sixm_telemetry::{MonotonicUs, SystemClock, VirtualClock};

    use super::super::{Carrier, ElectionConfig, TickSink, TickSlot, TickStats, Ticker};
    use super::*;

    /// A game in which it takes 1 µs to ask for the frame, and 2 µs for the thread.
    struct Native {
        clock: Arc<VirtualClock>,
        frame: Arc<AtomicI64>,
    }

    impl Carrier for Native {
        unsafe fn is_id_probe(&self, context: *mut ()) -> bool {
            context.is_null()
        }

        unsafe fn frame(&self) -> i64 {
            self.clock.advance(1);
            self.frame.load(Ordering::Relaxed)
        }

        unsafe fn thread(&self) -> i64 {
            self.clock.advance(2);
            5
        }
    }

    /// A tick of 300 µs.
    struct Tick(Arc<VirtualClock>);

    impl TickSink for Tick {
        unsafe fn on_tick(&mut self, _: TickStats) {
            self.0.advance(300);
        }
    }

    struct Rig {
        slot: TickSlot,
        clock: Arc<VirtualClock>,
        frame: Arc<AtomicI64>,
        registry: Registry,
        cost: Arc<FrameCost>,
    }

    fn rig() -> Rig {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let frame = Arc::new(AtomicI64::new(1));
        let registry = Registry::new();
        let cost = Arc::new(FrameCost::register(&registry, clock.clone()).expect("new"));
        let native = Native {
            clock: Arc::clone(&clock),
            frame: Arc::clone(&frame),
        };
        let config = ElectionConfig {
            elect_frames: 0,
            lost_frames: 90,
        };
        let sink = Box::new(Tick(Arc::clone(&clock)));
        let ticker = Ticker::new(Box::new(native), config, sink, clock.clone());
        let slot = TickSlot::new();
        slot.start(ticker.measured(Arc::clone(&cost)))
            .expect("free");
        Rig {
            slot,
            clock,
            frame,
            registry,
            cost,
        }
    }

    impl Rig {
        fn visit(&self) {
            let mut context = 0_i32;
            // SAFETY: the made-up game only looks whether there is a context.
            unsafe { self.slot.visit((&raw mut context).cast()) };
        }
    }

    fn histogram(registry: &Registry, wanted: &str) -> HistogramSnapshot {
        let mut samples = Vec::new();
        registry.snapshot(&mut samples);
        let found = samples.iter().find_map(|sample| match sample {
            Sample::Histogram { name, histogram } if *name == wanted => Some(*histogram),
            _ => None,
        });
        found.expect("registered")
    }

    #[test]
    fn a_frame_costs_all_its_visits_and_its_present() {
        let rig = rig();
        for frame in 1..=3 {
            rig.frame.store(frame, Ordering::Relaxed);
            // One with the tick, two without, and one for the id.
            (0..3).for_each(|_| rig.visit());
            // SAFETY: the made-up game only looks whether there is a context.
            unsafe { rig.slot.visit(std::ptr::null_mut()) };
            rig.cost.present(|| rig.clock.advance(40));
        }
        let of = |name| histogram(&rig.registry, name);
        let [frame, tick] = [names::CLIENT_FRAME_COST_US, names::CLIENT_TICK_COST_US].map(of);
        let [carrier, present] =
            [names::CLIENT_CARRIER_COST_NS, names::CLIENT_PRESENT_COST_US].map(of);
        // The third frame is not over.
        assert_eq!(
            (frame.count(), frame.sum()),
            (2, 2 * (300 + 3 + 1 + 1 + 40))
        );
        assert_eq!((tick.count(), tick.sum()), (3, 3 * 300));
        assert_eq!((carrier.count(), carrier.sum()), (9, 3 * 5_000));
        assert_eq!((present.count(), present.sum()), (3, 3 * 40));
    }

    #[test]
    fn bracket_of_an_empty_body_is_within_one_bucket() {
        let registry = Registry::new();
        let cost = FrameCost::register(&registry, Arc::new(SystemClock)).expect("new");
        for _ in 0..1_000 {
            cost.begin().end_visit(None);
            cost.present(|| {});
            cost.end_frame();
        }
        // Half of them, because the computer may do something else meanwhile.
        let median = |name| histogram(&registry, name).percentile(0.5);
        assert_eq!(median(names::CLIENT_FRAME_COST_US), PER_FRAME_BOUNDS_US[0]);
        assert_eq!(median(names::CLIENT_PRESENT_COST_US), PRESENT_BOUNDS_US[0]);
        assert!(median(names::CLIENT_CARRIER_COST_NS) < 1_000);
    }

    #[test]
    fn window_reports_p50_p99_max() {
        let rig = rig();
        let mut window = Window::default();
        let mut line = || {
            let mut samples = Vec::new();
            rig.registry.snapshot(&mut samples);
            window.roll(&mut samples);
            export::log_line(&samples)
        };
        rig.cost.present(|| rig.clock.advance(900));
        let first = line();
        for cost in 1..=100 {
            rig.cost.present(|| rig.clock.advance(cost));
        }
        let second = line();
        let name = names::CLIENT_PRESENT_COST_US;
        let has = |line: &str, field: &str| line.contains(&format!("{name}_{field}"));
        assert!(has(&first, "max=900"), "{first}");
        for field in ["p50=50 ", "p99=100 ", "max=100 ", "count=100"] {
            assert!(has(&second, field), "{field} in {second}");
        }
    }

    #[test]
    fn present_bracket_compiles_and_reports_once_per_present() {
        let rig = rig();
        for _ in 0..5 {
            assert_eq!(rig.cost.present(|| "drawn"), "drawn");
        }
        assert_eq!(rig.cost.presented(), 5);
        rig.cost.present(|| rig.clock.advance(400));
        assert_eq!(rig.cost.budget_left(), Duration::from_micros(600));
        rig.cost.present(|| rig.clock.advance(700));
        assert_eq!(rig.cost.budget_left(), Duration::ZERO);
        let present = histogram(&rig.registry, names::CLIENT_PRESENT_COST_US);
        assert_eq!(present.count(), 7);
    }

    /// Counts how often it is read.
    #[derive(Default)]
    struct Counting(AtomicU32);

    impl Clock for Counting {
        fn monotonic_us(&self) -> MonotonicUs {
            self.0.fetch_add(1, Ordering::Relaxed);
            MonotonicUs(0)
        }

        fn unix_ms(&self) -> i64 {
            0
        }
    }

    #[test]
    fn bracket_is_absent_when_metrics_are_disabled() {
        let clock = Arc::new(Counting::default());
        let made_up = Arc::new(VirtualClock::new(0, 0));
        let native = Native {
            clock: Arc::clone(&made_up),
            frame: Arc::new(AtomicI64::new(1)),
        };
        let config = ElectionConfig {
            elect_frames: 0,
            lost_frames: 90,
        };
        let ticker = Ticker::new(
            Box::new(native),
            config,
            Box::new(Tick(made_up)),
            clock.clone(),
        );
        let slot = TickSlot::new();
        slot.start(ticker).expect("free");
        let mut context = 0_i32;
        for _ in 0..10 {
            // SAFETY: the made-up game only looks whether there is a context.
            unsafe { slot.visit((&raw mut context).cast()) };
        }
        // Before and after the one tick.
        assert_eq!(clock.0.load(Ordering::Relaxed), 2);
    }
}
