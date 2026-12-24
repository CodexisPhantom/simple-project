//! B8: a tick allocates nothing once its buffers exist, and only then.

use std::backtrace::Backtrace;
use std::cell::RefCell;

use super::*;

thread_local! {
    static FIRST: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Keeps where the first counted allocation of this thread was made, for the message of a failure.
pub fn remember_the_first() {
    // Taking a backtrace allocates.
    COUNTING.set(false);
    FIRST.with_borrow_mut(|first| {
        first.get_or_insert_with(|| Backtrace::force_capture().to_string());
    });
    COUNTING.set(true);
}

/// The frames of the first allocation that are in this workspace.
fn first_allocation() -> String {
    let trace = FIRST.take().unwrap_or_default();
    let ours = trace.lines().filter(|line| line.contains("sixm"));
    ours.skip_while(|line| line.contains("CountingAllocator") || line.contains("remember_the"))
        .take(3)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Runs a tick with everybody walking, and returns how often the server allocated in it.
fn tick(simulation: &mut Simulation, bots: &mut [Bot], tick: u32) -> usize {
    let before = ALLOCATIONS.get();
    COUNTING.set(true);
    simulation.step(Tick(tick));
    COUNTING.set(false);
    for bot in bots {
        bot.listen();
        bot.walk(Tick(tick));
    }
    ALLOCATIONS.get() - before
}

fn join(joins: &mpsc::Sender<ClientLink>, session: u32, simulation: &Simulation) -> Bot {
    Bot::join(joins, session, simulation.metrics.dropped)
}

/// Two players for 10 000 ticks, 5 min and 33 s of a server.
#[test]
fn a_steady_tick_allocates_nothing() {
    const LAST: u32 = 10_100;
    let registry = Registry::new();
    let (mut simulation, joins) = simulation(&registry);
    let mut bots = [1, 2].map(|session| join(&joins, session, &simulation));
    let (allocations, first, bots) = on_sim_thread(move || {
        // The first ticks grow what is kept.
        for now in 0..100 {
            tick(&mut simulation, &mut bots, now);
        }
        FIRST.take();
        let all = (100..=LAST).map(|now| tick(&mut simulation, &mut bots, now));
        (all.sum::<usize>(), first_allocation(), bots)
    });
    assert_eq!(allocations, 0, "{first}");
    for (bot, session) in bots.iter().zip([1, 2]) {
        let (server, own) = bot.time().expect("a TimeSync");
        assert_eq!(server, LAST - LAST % 30 - session, "one every 30 ticks");
        assert_eq!(own, server - 1, "the newest input the server has");
        assert_eq!(bot.replica.own().count(), 1);
        let other = bot.replica.remote().next().expect("the other one");
        let Some((_, EntityState::Ped(ped))) = other.state else {
            panic!("{other:?}");
        };
        assert!(ped.position[1] > 500.0, "{:?}", ped.position);
    }
}

/// As many players as the plan has, all in one place, so that every set is full.
#[test]
fn a_steady_tick_of_a_full_server_allocates_nothing() {
    let registry = Registry::new();
    let (mut simulation, joins) = simulation(&registry);
    let (allocations, first, shown, early) = on_sim_thread(move || {
        let mut bots = Vec::new();
        for now in 0..80 {
            for session in bots.len()..128.min(bots.len() + 4) {
                bots.push(join(&joins, session as u32 + 1, &simulation));
            }
            tick(&mut simulation, &mut bots, now);
        }
        FIRST.take();
        let early = |bots: &[Bot]| bots.iter().map(|bot| bot.early).sum::<usize>();
        let before = early(&bots);
        // Few, because the clients take most of the time here, from whatever test runs beside it.
        let all = (80..170).map(|now| tick(&mut simulation, &mut bots, now));
        let all: usize = all.sum();
        let shown = bots.iter().map(|bot| bot.replica.remote().count());
        (all, first_allocation(), shown.min(), early(&bots) - before)
    });
    assert_eq!(allocations, 0, "{first}");
    assert_eq!(shown, Some(63), "everyone sees as many as fit");
    assert_eq!(early, 0, "all spawns came long ago");
}

/// The counter counts: a join costs allocations, and the ticks around it and after a leave do not.
#[test]
fn only_a_join_allocates() {
    let registry = Registry::new();
    let (mut simulation, joins) = simulation(&registry);
    let dropped = simulation.metrics.dropped;
    let (windows, first) = on_sim_thread(move || {
        let mut bots = vec![join(&joins, 1, &simulation), join(&joins, 2, &simulation)];
        let mut window = |bots: &mut Vec<Bot>, from: u32| -> usize {
            FIRST.take();
            let all = (from..from + 100).map(|now| tick(&mut simulation, bots, now));
            all.sum()
        };
        let mut windows = vec![window(&mut bots, 0), window(&mut bots, 100)];
        bots.push(Bot::join(&joins, 3, dropped));
        windows.extend([window(&mut bots, 200), window(&mut bots, 300)]);
        bots.pop();
        window(&mut bots, 400);
        windows.push(window(&mut bots, 500));
        (windows, first_allocation())
    });
    let allocates: Vec<_> = windows.iter().map(|&count| count > 0).collect();
    assert_eq!(
        allocates,
        [true, false, true, false, false],
        "{windows:?} {first}"
    );
}
