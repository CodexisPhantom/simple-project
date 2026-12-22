use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::io::Write;
use std::sync::atomic::AtomicI64;
use std::sync::{Mutex, PoisonError};

use sixm_sync::EnvironmentConfig;
use sixm_telemetry::metrics::Sample;

use super::*;

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

struct CountingAllocator;

// SAFETY: every method forwards to the system allocator with unchanged layout
// and pointer arguments.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.with(Cell::get) {
            ALLOCATIONS.with(|count| count.set(count.get() + 1));
        }
        // SAFETY: forwarded unchanged from this allocator method.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: forwarded unchanged from this allocator method.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// Time that moves only when the loop sleeps or a step says it worked.
#[derive(Default)]
struct FakeTime {
    now: AtomicI64,
    /// Every sleep lasts this much too long, as a real one does.
    oversleep_us: i64,
}

impl FakeTime {
    fn work(&self, us: i64) {
        self.now.fetch_add(us, Ordering::Relaxed);
    }
}

impl Pacer for FakeTime {
    fn now_us(&self) -> i64 {
        self.now.load(Ordering::Relaxed)
    }

    fn sleep_us(&self, us: u64) {
        self.work(us as i64 + self.oversleep_us);
    }
}

fn simulation(registry: &Registry) -> (Simulation, Producer<Client>) {
    let metrics = SimMetrics::register(registry).expect("new registry");
    let (joins, new_clients) = queue(JOIN_QUEUE, metrics.dropped);
    let simulation = Simulation {
        world: WorldTick::default(),
        environment: Environment::new(EnvironmentConfig::default(), Tick(0)),
        announcements: Vec::with_capacity(1),
        clients: Vec::new(),
        joins: new_clients,
        tick: Arc::default(),
        recorder: None,
        metrics,
    };
    (simulation, joins)
}

/// Runs `ticks` ticks whose body takes `work(n)` µs and returns when each began.
fn begins(ticks: usize, time: &FakeTime, work: impl Fn(usize) -> i64) -> (Vec<i64>, Vec<u32>) {
    let registry = Registry::new();
    let (mut simulation, _joins) = simulation(&registry);
    let stop = AtomicBool::new(false);
    let (mut begun, mut numbers) = (Vec::new(), Vec::new());
    simulation.run(time, &stop, |_, tick| {
        time.work(work(begun.len()));
        begun.push(time.now_us() - work(begun.len()));
        numbers.push(tick.0);
        stop.store(begun.len() == ticks, Ordering::Relaxed);
    });
    (begun, numbers)
}

fn on_sim_thread<T: Send>(body: impl FnOnce() -> T + Send) -> T {
    thread::scope(|scope| {
        thread::Builder::new()
            .name(THREAD_NAME.to_owned())
            .spawn_scoped(scope, body)
            .expect("spawn")
            .join()
            .expect("the simulation thread")
    })
}

#[test]
fn ten_thousand_ticks_do_not_drift() {
    let time = FakeTime {
        oversleep_us: 900,
        ..FakeTime::default()
    };
    // Uneven work, with a tick over the whole period now and then.
    let (begun, numbers) = begins(
        10_000,
        &time,
        |n| if n % 500 == 499 { 40_000 } else { 3_000 },
    );
    assert!(numbers.iter().copied().eq(0..10_000));
    for (n, at) in begun.iter().enumerate() {
        let late = at - n as i64 * 1_000_000 / 30;
        assert!((0..33_333).contains(&late), "tick {n} is {late} us late");
    }
}

/// The same on the real clock. It takes five and a half minutes.
#[test]
#[ignore = "takes 333 s on an idle machine; run it when the tick loop changes"]
fn ten_thousand_real_ticks_do_not_drift() {
    let (begun, slowest) = real_ticks(10_000);
    let drift = begun[9_999] - begun[0] - 9_999 * 1_000_000 / 30;
    assert!(drift.abs() < 33_333, "{drift} us of drift");
    let mut periods: Vec<i64> = begun.windows(2).map(|pair| pair[1] - pair[0]).collect();
    periods.sort_unstable();
    let (p99, longest) = (
        periods[periods.len() * 99 / 100],
        periods[periods.len() - 1],
    );
    // A long period next to short ticks is a late wake-up by the system.
    println!("drift {drift} us, period p99 {p99} us, longest {longest} us, tick {slowest} us");
    assert!(longest < 2 * 33_333, "a period of {longest} us");
}

#[test]
fn sixty_real_ticks_keep_the_rate() {
    let (begun, _) = real_ticks(61);
    let total = begun[60] - begun[0];
    // Loose on purpose: a busy CI machine may start a tick late.
    assert!((1_900_000..2_100_000).contains(&total), "{total} us");
}

/// Runs `ticks` whole ticks on the system clock. Returns when each began and how
/// long the slowest took.
fn real_ticks(ticks: usize) -> (Vec<i64>, i64) {
    let registry = Registry::new();
    let (mut simulation, _joins) = simulation(&registry);
    let stop = AtomicBool::new(false);
    let mut begun = Vec::with_capacity(ticks);
    let mut slowest = 0;
    on_sim_thread(|| {
        simulation.run(&SystemClock, &stop, |simulation, tick| {
            let start = SystemClock.now_us();
            begun.push(start);
            simulation.step(tick);
            slowest = slowest.max(SystemClock.now_us() - start);
            stop.store(begun.len() == ticks, Ordering::Relaxed);
        });
    });
    (begun, slowest)
}

#[test]
fn a_long_stall_is_skipped_and_a_short_one_caught_up() {
    // 0.5 s is 15 ticks: every one of them still runs.
    let time = FakeTime::default();
    let (_, numbers) = begins(40, &time, |n| if n == 3 { 500_000 } else { 100 });
    assert!(numbers.iter().copied().eq(0..40));

    // Ten seconds are not simulated in a burst, and the counter follows the time.
    let time = FakeTime::default();
    let (begun, numbers) = begins(40, &time, |n| if n == 3 { 10_000_000 } else { 100 });
    assert_eq!(numbers[..5], [0, 1, 2, 3, 303]);
    let last = i64::from(numbers[39]) * 1_000_000 / 30;
    assert_eq!(begun[39], last, "back on schedule");
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_tick_over_budget_counts_once_and_logs_once() {
    let registry = Registry::new();
    let (mut simulation, _joins) = simulation(&registry);
    let log = Log::default();
    let sink = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || sink.clone())
        .with_ansi(false)
        .finish();
    let time = FakeTime::default();
    let stop = AtomicBool::new(false);
    tracing::subscriber::with_default(subscriber, || {
        simulation.run(&time, &stop, |_, tick| {
            // Exactly the budget is not an overrun.
            time.work(if tick.0 == 5 {
                TICK_BUDGET_US + 1
            } else {
                TICK_BUDGET_US
            });
            stop.store(tick.0 == 9, Ordering::Relaxed);
        });
    });
    assert_eq!(simulation.metrics.overruns.get(), 1);
    let log = String::from_utf8(log.0.lock().expect("log").clone()).expect("utf-8");
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(log.contains("WARN") && log.contains("tick=5"), "{log}");

    let mut samples = Vec::new();
    registry.snapshot(&mut samples);
    let ticks = samples.iter().find_map(|sample| match sample {
        Sample::Histogram { name, histogram } if *name == names::SERVER_TICK_US => {
            Some((histogram.count(), histogram.max()))
        }
        _ => None,
    });
    assert_eq!(ticks, Some((10, 16_601)));
}

#[test]
fn the_observed_rate_is_reported() {
    let registry = Registry::new();
    let (mut simulation, _joins) = simulation(&registry);
    let time = FakeTime::default();
    let stop = AtomicBool::new(false);
    let mut ran = 0;
    simulation.run(&time, &stop, |_, _| {
        // Twice the period: the server can only do 15 Hz.
        time.work(66_667);
        ran += 1;
        stop.store(ran == 300, Ordering::Relaxed);
    });
    assert_eq!(simulation.metrics.rate_hz.get(), 15);
}

#[test]
fn a_steady_tick_allocates_nothing() {
    let registry = Registry::new();
    let (mut simulation, joins) = simulation(&registry);
    let (control, mut messages) = queue(CONTROL_QUEUE, simulation.metrics.dropped);
    let session = SessionId(1);
    assert!(joins.push(Client { session, control }));

    let (allocations, received) = on_sim_thread(move || {
        simulation.step(Tick(0));
        COUNTING.set(true);
        let mut received = 0;
        for tick in 1..=1_000 {
            simulation.step(Tick(tick));
            received += messages.drain().count();
        }
        COUNTING.set(false);
        (ALLOCATIONS.get(), received)
    });
    assert_eq!(allocations, 0);
    // The first is from the join, before the count.
    assert_eq!(
        received,
        1 + 33 + 1,
        "one TimeSync per 30 ticks, one Environment per 900"
    );
}

#[test]
fn a_client_whose_connection_ended_is_forgotten() {
    let registry = Registry::new();
    let (mut simulation, joins) = simulation(&registry);
    let (control, messages) = queue(CONTROL_QUEUE, simulation.metrics.dropped);
    joins.push(Client {
        session: SessionId(1),
        control,
    });
    on_sim_thread(move || {
        simulation.step(Tick(0));
        assert_eq!(simulation.metrics.players.get(), 1);
        drop(messages);
        for tick in 1..=30 {
            simulation.step(Tick(tick));
        }
        assert_eq!(simulation.metrics.players.get(), 0);
    });
}

#[tokio::test]
#[should_panic(expected = "must run on the simulation thread")]
async fn a_tick_inside_the_runtime_is_refused() {
    let (mut simulation, _joins) = simulation(&Registry::new());
    simulation.step(Tick(0));
}

/// What a joining client hears first, and that everyone hears the heartbeat.
#[test]
fn a_client_is_told_the_time_as_it_joins() {
    let registry = Registry::new();
    let (mut simulation, joins) = simulation(&registry);
    let dropped = simulation.metrics.dropped;
    on_sim_thread(move || {
        let mut ends = Vec::new();
        for (session, joined) in [(1, 0), (2, 300)] {
            let (control, messages) = queue(CONTROL_QUEUE, dropped);
            joins.push(Client {
                session: SessionId(session),
                control,
            });
            ends.push(messages);
            simulation.step(Tick(joined));
        }
        simulation.step(Tick(900));

        let heard = ends.iter_mut().map(|messages| {
            let environments = messages.drain().filter_map(|message| match message {
                ControlMessage::Environment {
                    version,
                    minute_of_day,
                    ..
                } => Some((version, minute_of_day)),
                _ => None,
            });
            environments.collect::<Vec<_>>()
        });
        let heard: Vec<_> = heard.collect();
        // 10:00 at the start, and a minute per second.
        assert_eq!(heard, [[(1, 600), (3, 630)], [(2, 610), (3, 630)]]);
    });
}
