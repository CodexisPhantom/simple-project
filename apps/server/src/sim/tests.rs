use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::Write;
use std::sync::atomic::AtomicI64;
use std::sync::{Mutex, PoisonError};

use sixm_net::Datagram;
use sixm_proto::limits::MAX_CONTROL_BACKLOG;
use sixm_proto::update::InputFrame;
use sixm_proto::{BagValue, LeaveReason, MAX_DATAGRAM_PAYLOAD};
use sixm_resources::ServerConfig;
use sixm_scripting::Violation;
use sixm_security::Principal;
use sixm_sync::{
    CreateConfig, Creator, EntityState, EnvironmentConfig, ModelList, PlayersConfig, Replica,
    SnapshotConfig,
};
use sixm_telemetry::VirtualClock;
use sixm_telemetry::metrics::Sample;

use super::*;
use crate::link::{CONTROL_QUEUE, Outbound};

#[path = "tests/steady.rs"]
mod steady;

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
            steady::remember_the_first();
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

/// A server without a single package.
pub fn no_resources() -> Resources {
    let nowhere = std::env::temp_dir().join("sixm-no-such-folder");
    let bans = sixm_security::Bans::load(&nowhere.join("bans.toml")).expect("nobody");
    let made = crate::resources::resources(&nowhere, ServerConfig::default(), None, bans);
    made.expect("nothing to read").0
}

/// The players of an empty world.
pub fn players(registry: &Registry) -> Players {
    let counter = |name| registry.counter(name).expect("new registry");
    let creator = Creator::new(
        CreateConfig::default(),
        ModelList::default(),
        counter(names::SERVER_ENTITY_CREATE_DENIED_TOTAL),
        counter(names::SERVER_ENTITIES_SPAWNED_TOTAL),
    );
    let rejects = counter(names::SERVER_VALIDATION_REJECTS_TOTAL);
    Players::new(PlayersConfig::default(), creator, rejects)
}

fn simulation(registry: &Registry) -> (Simulation, mpsc::Sender<ClientLink>) {
    let metrics = SimMetrics::register(registry).expect("new registry");
    let (joins, new_clients) = mpsc::channel(JOIN_QUEUE);
    let simulation = Simulation {
        world: WorldTick::default(),
        environment: Environment::new(EnvironmentConfig::default(), Tick(0)),
        players: players(registry),
        resources: no_resources(),
        announcements: Vec::with_capacity(1),
        clients: Vec::new(),
        places: Places::default(),
        leaving: Vec::new(),
        joins: new_clients,
        tick: Arc::default(),
        recorder: None,
        metrics,
        received: 0,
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
    let late = |tick: usize| begun[tick] - begun[0] - tick as i64 * 1_000_000 / 30;
    // A busy CI machine starts ticks late, but in one second not all of them.
    let [first, second] = [0..30, 30..60].map(|ticks| ticks.map(late).min().expect("ticks"));
    let drift = second - first;
    assert!(drift.abs() < 50_000, "{drift} us in a second");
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

/// What a client reads of what waits for its control stream.
fn message(waiting: Outbound) -> ControlMessage {
    match waiting {
        Outbound::One(message) => message,
        Outbound::Packed(bytes) => sixm_proto::read_control(&bytes).expect("packed here"),
    }
}

/// The network end of a client, and what the client makes of what it is sent.
struct Bot {
    net: NetLink,
    /// The flood limit counts per second, and these tests run faster than time.
    clock: Arc<VirtualClock>,
    replica: Replica,
    heard: Vec<ControlMessage>,
    /// Snapshots that came before the spawn they need.
    early: usize,
    ped: Option<(sixm_common::EntityId, EntityState)>,
}

impl Bot {
    fn join(joins: &mpsc::Sender<ClientLink>, session: u32, dropped: Counter) -> Self {
        let name = format!("bot-{session}");
        let principal = Principal::dev(&name);
        let clock = Arc::new(VirtualClock::new(0, 0));
        let (client, net) = link(
            SessionId(session),
            None,
            name,
            principal,
            clock.clone(),
            tokio::sync::watch::channel(Default::default()).1,
            dropped,
        );
        assert!(joins.try_send(client).is_ok(), "room in the queue");
        Self {
            net,
            clock,
            replica: Replica::new(&SnapshotConfig::default()),
            heard: Vec::new(),
            early: 0,
            ped: None,
        }
    }

    /// Reads everything that waits.
    fn listen(&mut self) {
        for message in self.net.control.drain().map(message) {
            match message {
                ControlMessage::EntitySpawned {
                    entity,
                    kind,
                    model,
                } => {
                    let entity = sixm_common::EntityId::from_bits(entity);
                    self.replica.spawned(entity, kind, model).expect("room");
                }
                ControlMessage::EntityExit { entity } => {
                    let entity = sixm_common::EntityId::from_bits(entity);
                    self.replica.exited(entity).expect("a known entity");
                }
                other => self.heard.push(other),
            }
        }
        for datagram in self.net.datagrams.drain() {
            // A join says more than the control queue holds, so a snapshot may come before what it
            // needs to be read. A client drops such a one and does not ack it.
            match self.replica.receive(&datagram) {
                Err(
                    sixm_proto::Error::UnknownHandle { .. }
                    | sixm_proto::Error::MissingBaseline { .. },
                ) => self.early += 1,
                received => drop(received.expect("readable")),
            }
        }
    }

    /// Walks 5 cm and says so.
    fn walk(&mut self, now: Tick) {
        self.clock.advance(1_000_000 / i64::from(TICK_HZ));
        if self.ped.is_none() {
            let own = self.replica.own().next();
            self.ped = own.and_then(|own| Some((own.entity, own.state?.1)));
        }
        let Some((_, EntityState::Ped(ped))) = &mut self.ped else {
            return;
        };
        ped.position[1] += 0.05;
        ped.speed = 1.5;
        ped.movement = sixm_proto::MovementState::Walk;
        let input = InputFrame {
            move_axis: [0.0, 1.0],
            camera: [0.0; 2],
            buttons: 0,
            tick: now,
        };
        let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
        let owned = [self.ped.expect("a ped")];
        let update = self.replica.write_update(&mut buffer, now, input, &owned);
        let update = Datagram::from_slice(update.expect("fits"), MAX_DATAGRAM_PAYLOAD);
        self.net.inbox.receive(update.expect("fits"));
    }

    /// The last tick it was told, and the tick of its own that came with it.
    fn time(&self) -> Option<(u32, u32)> {
        self.heard.iter().rev().find_map(|message| match message {
            ControlMessage::TimeSync {
                server_tick,
                client_tick,
            } => Some((*server_tick, *client_tick)),
            _ => None,
        })
    }
}

/// Who is there, and what each of them is to be told of the others: `None` for a join.
#[derive(Default)]
struct Street {
    bots: Vec<(u32, Bot)>,
    told: HashMap<u32, Vec<(u32, Option<LeaveReason>)>>,
}

impl Street {
    fn join(&mut self, joins: &mpsc::Sender<ClientLink>, session: u32, dropped: Counter) {
        for &(other, _) in &self.bots {
            self.told.entry(session).or_default().push((other, None));
            self.told.entry(other).or_default().push((session, None));
        }
        let bot = Bot::join(joins, session, dropped);
        self.bots.push((session, bot));
    }

    /// Lets those go that `goes` picks, every second one without a word.
    fn leave(&mut self, goes: impl Fn(u32) -> bool) -> usize {
        let (leaving, staying) = std::mem::take(&mut self.bots)
            .into_iter()
            .partition::<Vec<_>, _>(|&(session, _)| goes(session));
        self.bots = staying;
        let gone = leaving.len();
        for (session, bot) in leaving {
            // In the same tick it asked for something, and the answer is now for nobody.
            let seat = sixm_proto::Seat::Driver;
            let ask = ControlMessage::SeatRequest { vehicle: 1, seat };
            assert!(bot.net.messages.push(ask));
            let reason = match session % 2 {
                0 => {
                    bot.net.left.send(LeaveReason::Quit).expect("listening");
                    LeaveReason::Quit
                }
                _ => LeaveReason::Timeout,
            };
            for &(other, _) in &self.bots {
                let told = self.told.entry(other).or_default();
                told.push((session, Some(reason)));
            }
        }
        gone
    }
}

#[test]
fn many_join_and_many_leave_and_each_is_told_of_each_once() {
    let registry = Registry::new();
    let (mut simulation, joins) = simulation(&registry);
    let dropped = simulation.metrics.dropped;
    on_sim_thread(move || {
        let mut street = Street::default();
        // 256, and then 128 more, as fast as they are let in.
        for tick in 0..48 {
            for place in 1..=8 {
                street.join(&joins, tick * 8 + place, dropped);
            }
            simulation.step(Tick(tick));
            street.bots.iter_mut().for_each(|(_, bot)| bot.listen());
        }
        assert_eq!(street.leave(|session| session % 3 != 0), 256);
        // Others take the ids that are free now, in the same tick.
        let newcomers = 385..=392;
        for session in newcomers.clone() {
            street.join(&joins, session, dropped);
        }
        // The queue holds a part of what there is to say, and the rest follows as the bots read.
        for tick in 48..48 + 2048 / CONTROL_QUEUE as u32 {
            simulation.step(Tick(tick));
            street.bots.iter_mut().for_each(|(_, bot)| bot.listen());
        }

        assert_eq!(simulation.clients.len(), 136);
        for (session, bot) in &street.bots {
            let told = bot.heard.iter().filter_map(|message| match message {
                ControlMessage::PlayerJoined { session, .. } => Some((*session, None)),
                ControlMessage::PlayerLeft { session, reason } => Some((*session, Some(*reason))),
                _ => None,
            });
            let told: Vec<_> = told.collect();
            assert_eq!(told, street.told[session], "session {session}");
            let is_denied = |it: &ControlMessage| matches!(it, ControlMessage::SeatDenied { .. });
            assert!(!bot.heard.iter().any(is_denied), "session {session}");
        }
        for (at, (client, link)) in simulation.clients.iter().enumerate() {
            assert_eq!(simulation.places.of_client(*client), Some(at));
            assert_eq!(simulation.places.of_session(link.session), Some(at));
        }
    });
}

/// Joins that find the queue full wait, and get in first come, first served, eight a tick.
#[test]
fn joins_that_wait_get_in_in_the_order_they_came() {
    const JOINING: u32 = 200;
    let registry = Registry::new();
    let (mut simulation, joins) = simulation(&registry);
    let handle = SimHandle {
        joins,
        tick: Arc::default(),
        offers: tokio::sync::watch::channel(Default::default()).1,
        dropped: simulation.metrics.dropped,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    // Held to the end: a dropped link is a player who left.
    let links: Vec<_> = (1..=JOINING)
        .map(|session| {
            let handle = handle.clone();
            let joining = runtime.spawn(async move {
                let name = format!("bot-{session}");
                let principal = Principal::dev(&name);
                handle.join(SessionId(session), None, name, principal).await
            });
            // Until it waits, so that they line up in this order.
            runtime.block_on(tokio::task::yield_now());
            joining
        })
        .collect();
    on_sim_thread(move || {
        for tick in 0..JOINING / 8 {
            simulation.step(Tick(tick));
            assert_eq!(simulation.clients.len(), 8 * (tick as usize + 1));
            runtime.block_on(tokio::task::yield_now());
        }
        let admitted = simulation.clients.iter().map(|(_, link)| link.session.0);
        assert!(admitted.eq(1..=JOINING));
        assert_eq!(links.len(), JOINING as usize);
    });
}

/// Each step begins where the one before ended, so all that can be missing is before the first.
#[test]
fn every_step_of_a_tick_is_measured_once() {
    let registry = Registry::new();
    let (mut simulation, _joins) = simulation(&registry);
    let clock = SystemClock;
    let took = on_sim_thread(move || {
        let began = clock.now_us();
        for tick in 0..50 {
            simulation.step(Tick(tick));
        }
        clock.now_us() - began
    });
    let mut samples = Vec::new();
    registry.snapshot(&mut samples);
    let steps: Vec<_> = samples
        .iter()
        .filter_map(|sample| match sample {
            Sample::Histogram { name, histogram } if name.contains("_step_") => Some(histogram),
            _ => None,
        })
        .collect();
    assert_eq!(steps.len(), 8);
    assert!(steps.iter().all(|step| step.count() == 50), "{steps:?}");
    let all: u64 = steps.iter().map(|step| step.sum()).sum();
    // Whole microseconds: the end may be one early.
    assert!(all <= took.unsigned_abs() + 1, "{all} of {took} µs");
}

/// No resource runs, so that each event is one the client was told nothing of.
#[test]
fn net_events_nobody_declared_are_counted_and_end_the_session() {
    let registry = Registry::new();
    let (mut simulation, joins) = simulation(&registry);
    let mut bot = Bot::join(&joins, 1, simulation.metrics.dropped);
    on_sim_thread(move || {
        simulation.step(Tick(0));
        for tick in 1..=16 {
            assert!(bot.net.ending.try_recv().is_err());
            let event = ControlMessage::NetEvent {
                resource: 9,
                event: 0,
                payload: Vec::new(),
            };
            assert!(bot.net.messages.push(event));
            simulation.step(Tick(tick));
            assert_eq!(simulation.metrics.event_rejects.get(), u64::from(tick));
        }
        assert_eq!(
            bot.net.ending.try_recv(),
            Ok(Ending::Events(Violation::Schema))
        );
    });
}

#[test]
fn a_client_writes_state_for_its_own_ped_only() {
    let registry = Registry::new();
    let (mut simulation, joins) = simulation(&registry);
    let mut bots = [1, 2].map(|session| Bot::join(&joins, session, simulation.metrics.dropped));
    on_sim_thread(move || {
        for tick in 0..8 {
            simulation.step(Tick(tick));
            for bot in &mut bots {
                bot.listen();
            }
        }
        let peds = [0, 1].map(|index: usize| {
            let own = bots[index].replica.own().next();
            own.expect("its ped").entity
        });
        for (tick, ped) in (8..).zip(peds) {
            let state = ControlMessage::StateBag {
                bag: BagScope::Entity(ped.bits()),
                key: "job".to_owned(),
                value: Some(BagValue::Text("cook".to_owned())),
            };
            assert!(bots[0].net.messages.push(state));
            simulation.step(Tick(tick));
        }
        assert_eq!(simulation.metrics.state_rejects.get(), 1);
        // Both see the ped of the first, and only the one who was wrong hears of the other.
        let jobs = bots.each_mut().map(|bot| {
            bot.listen();
            let heard = bot.heard.iter().filter_map(|message| match message {
                ControlMessage::StateBag { bag, value, .. } => Some((*bag, value.is_some())),
                _ => None,
            });
            heard.collect::<Vec<_>>()
        });
        let [first, second] = peds.map(|ped| BagScope::Entity(ped.bits()));
        assert_eq!(
            jobs,
            [vec![(first, true), (second, false)], vec![(first, true)]]
        );
    });
}

#[test]
fn a_client_whose_connection_ended_is_forgotten() {
    let registry = Registry::new();
    let (mut simulation, joins) = simulation(&registry);
    let dropped = simulation.metrics.dropped;
    let [stays, quits, vanishes] = [1, 2, 3].map(|session| Bot::join(&joins, session, dropped));
    let mut stays = stays;
    on_sim_thread(move || {
        simulation.step(Tick(0));
        assert_eq!(simulation.metrics.players.get(), 3);
        assert_eq!(simulation.metrics.entities.get(), 3);
        quits.net.left.send(LeaveReason::Quit).expect("listening");
        drop(vanishes);
        simulation.step(Tick(1));
        assert_eq!(simulation.metrics.players.get(), 1);
        assert_eq!(simulation.metrics.entities.get(), 1);

        let left = stays
            .net
            .control
            .drain()
            .map(message)
            .filter_map(|message| match message {
                ControlMessage::PlayerLeft { session, reason } => Some((session, reason)),
                _ => None,
            });
        let left: Vec<_> = left.collect();
        assert_eq!(left, [(2, LeaveReason::Quit), (3, LeaveReason::Timeout)]);
    });
}

#[test]
fn a_client_that_breaks_the_rules_is_told_to_go() {
    let registry = Registry::new();
    let (mut simulation, joins) = simulation(&registry);
    let mut bot = Bot::join(&joins, 1, simulation.metrics.dropped);
    on_sim_thread(move || {
        simulation.step(Tick(0));
        for _ in 0..20 {
            assert_eq!(simulation.metrics.players.get(), 1);
            let garbage = Datagram::from_slice(&[0xff; 9], MAX_DATAGRAM_PAYLOAD);
            bot.net.inbox.receive(garbage.expect("nine bytes"));
        }
        simulation.step(Tick(1));
        assert_eq!(simulation.metrics.players.get(), 0);
        assert_eq!(bot.net.ending.try_recv(), Ok(Ending::Validation));
    });
}

/// The time of a server whose player walks on while the loop sleeps, once for far too long.
struct Asleep {
    time: FakeTime,
    bot: RefCell<Bot>,
    stop: AtomicBool,
}

impl Pacer for Asleep {
    fn now_us(&self) -> i64 {
        self.time.now_us()
    }

    fn sleep_us(&self, us: u64) {
        let tick = |us: i64| us * i64::from(TICK_HZ) / 1_000_000;
        let before = tick(self.now_us());
        let stall = if before == 30 { 3_000_000 } else { 0 };
        self.time.sleep_us(us + stall);
        let now = tick(self.now_us());
        let mut bot = self.bot.borrow_mut();
        bot.listen();
        for tick in before + 1..=now {
            bot.walk(Tick(tick as u32));
        }
        self.stop.store(now > 200, Ordering::Relaxed);
    }
}

#[test]
fn a_server_that_slept_too_long_does_not_blame_its_players() {
    let registry = Registry::new();
    let (mut simulation, joins) = simulation(&registry);
    let bot = Bot::join(&joins, 1, simulation.metrics.dropped);
    on_sim_thread(move || {
        let asleep = Asleep {
            time: FakeTime::default(),
            bot: RefCell::new(bot),
            stop: AtomicBool::new(false),
        };
        simulation.run(&asleep, &asleep.stop, Simulation::step);
        assert_eq!(simulation.metrics.players.get(), 1);
        let mut samples = Vec::new();
        registry.snapshot(&mut samples);
        let line = sixm_telemetry::metrics::export::log_line(&samples);
        assert!(
            line.contains(" sixm_server_validation_rejects_total=0 "),
            "{line}"
        );
    });
}

#[test]
fn a_refused_state_is_counted_in_the_metrics_line() {
    let registry = Registry::new();
    let (mut simulation, joins) = simulation(&registry);
    let mut bot = Bot::join(&joins, 1, simulation.metrics.dropped);
    on_sim_thread(move || {
        for tick in 0..8 {
            simulation.step(Tick(tick));
            bot.listen();
            bot.walk(Tick(tick));
        }
        // A kilometre in one tick.
        let Some((_, EntityState::Ped(ped))) = &mut bot.ped else {
            panic!("no ped")
        };
        ped.position[1] += 1_000.0;
        bot.walk(Tick(8));
        simulation.step(Tick(8));

        let mut samples = Vec::new();
        registry.snapshot(&mut samples);
        let line = sixm_telemetry::metrics::export::log_line(&samples);
        assert!(
            line.contains(" sixm_server_validation_rejects_total=1 "),
            "{line}"
        );
        // What the console's `metrics` shows.
        let table = sixm_telemetry::metrics::export::table(&samples);
        let row = table
            .lines()
            .find(|row| row.contains("sixm_server_validation_rejects_total"));
        let row = row.unwrap_or_else(|| panic!("{table}"));
        assert_eq!(row.split_whitespace().last(), Some("1"), "{table}");
    });
}

#[test]
fn a_client_that_does_not_read_is_told_to_go() {
    let registry = Registry::new();
    let (mut simulation, joins) = simulation(&registry);
    let mut bot = Bot::join(&joins, 1, simulation.metrics.dropped);
    on_sim_thread(move || {
        simulation.step(Tick(0));
        assert!(bot.net.ending.is_empty());
        // As much as a join may bring can wait. What comes on top of that has no room.
        for _ in 0..MAX_CONTROL_BACKLOG {
            simulation.clients[0].1.tell(ControlMessage::TimeSync {
                server_tick: 0,
                client_tick: 0,
            });
        }
        let waiting = bot.net.control.len();
        assert_eq!(waiting, CONTROL_QUEUE, "the queue is as small as ever");
        assert_eq!(bot.net.ending.try_recv(), Ok(Ending::TooSlow));
        simulation.step(Tick(1));
        assert_eq!(simulation.metrics.players.get(), 0);
    });
}

/// A join says at once the name of every player there is, and a spawn of those around.
#[test]
fn a_join_that_says_more_than_the_queue_holds_gets_in() {
    // Many times what the queue holds. A full world of 2047 others passes too.
    const OTHERS: u32 = 1100;
    let registry = Registry::new();
    let (mut simulation, joins) = simulation(&registry);
    // The others need no client: what counts is what they mean for the one who joins.
    let world = simulation.world.world_mut();
    for session in 2..2 + OTHERS {
        let players = &mut simulation.players;
        let joined = players.join(world, SessionId(session), None, "other", Tick(0));
        joined.expect("room");
        players.notices().for_each(drop);
    }
    let mut bot = Bot::join(&joins, 1, simulation.metrics.dropped);
    on_sim_thread(move || {
        let (mut names, mut spawns) = (0, 0);
        // The queue holds a part of it, and the rest follows as the client reads.
        for tick in 0..=OTHERS.div_ceil(CONTROL_QUEUE as u32) {
            simulation.step(Tick(tick));
            for message in bot.net.control.drain().map(message) {
                match message {
                    ControlMessage::PlayerJoined { .. } => names += 1,
                    ControlMessage::EntitySpawned { .. } => spawns += 1,
                    _ => {}
                }
            }
        }
        assert!(bot.net.ending.is_empty(), "it was told to go");
        assert_eq!(names, OTHERS);
        assert_eq!(spawns, 64, "its ped and those around it");
        assert_eq!(simulation.metrics.players.get(), 1);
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
        let mut bots = Vec::new();
        for (session, joined) in [(1, 0), (2, 300)] {
            bots.push(Bot::join(&joins, session, dropped));
            simulation.step(Tick(joined));
        }
        simulation.step(Tick(900));

        let heard = bots.iter_mut().map(|bot| {
            let environments = bot.net.control.drain().map(message);
            let environments = environments.filter_map(|message| match message {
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
