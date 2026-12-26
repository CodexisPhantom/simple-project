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

/// A server with one resource, whose script is `script` and may make vehicles.
fn with_script(
    registry: &Registry,
    test: &str,
    script: &str,
) -> (Simulation, mpsc::Sender<ClientLink>) {
    let folder = std::env::temp_dir().join(format!("sixm-{test}-{}", std::process::id()));
    let package = folder.join("resources/cars");
    std::fs::create_dir_all(package.join("server")).expect("a folder");
    let manifest = "manifest_version = 1\nname = \"cars\"\nversion = \"1.0.0\"\nauthor = \"a\"\n\
                    description = \"d\"\nlicense = \"MIT\"\nserver_scripts = [\"server/main.lua\"]\n\
                    capabilities = [\"game.spawn\"]\n[limits]\ncpu_ms_per_tick = 200\n";
    std::fs::write(package.join("resource.toml"), manifest).expect("resource.toml");
    std::fs::write(package.join("server/main.lua"), script).expect("main.lua");
    let config = sixm_resources::parse_server_toml(
        "[resources]\nstart = [\"cars\"]\nmax_cpu_ms_per_tick = 200\n[capabilities.cars]\ngrant = [\"game.spawn\"]\n",
    );
    let bans = sixm_security::Bans::load(&folder.join("bans.toml")).expect("nobody");
    let made = crate::resources::resources(&folder, config.expect("server.toml"), None, bans);

    let (mut simulation, joins) = simulation(registry);
    simulation.resources = made.expect("the resource").0;
    let counters = Registry::new();
    let counter = |name| counters.counter(name).expect("new registry");
    let models = ModelList::new([("sultan".to_owned(), 1)], None);
    simulation.resources.api().create_with(Creator::new(
        CreateConfig::default(),
        models,
        counter(names::SERVER_ENTITY_CREATE_DENIED_TOTAL),
        counter(names::SERVER_ENTITIES_SPAWNED_TOTAL),
    ));
    (simulation, joins)
}

/// As many vehicles as a routing bucket takes by default.
const FILL: &str = r#"for i = 1, 256 do
    cars[i] = CreateVehicle({ model = "sultan", at = vector.create(i, 0, 0), heading = 0 })
end"#;

/// What a script made stays swept and replicated without an allocation.
#[test]
fn no_alloc_in_ticks_with_what_a_script_made() {
    let registry = Registry::new();
    let script = format!("local cars = {{}}\n{FILL}");
    let (mut simulation, joins) = with_script(&registry, "made", &script);
    let mut bots = [1, 2].map(|session| join(&joins, session, &simulation));
    let (allocations, first, live) = on_sim_thread(move || {
        simulation.with_world(Resources::boot);
        for now in 0..100 {
            tick(&mut simulation, &mut bots, now);
        }
        FIRST.take();
        let all = (100..1_100).map(|now| tick(&mut simulation, &mut bots, now));
        let all: usize = all.sum();
        let live = simulation.world.world().live_count();
        (all, first_allocation(), live)
    });
    assert_eq!(allocations, 0, "{first}");
    assert_eq!(live, 258, "256 vehicles and two players");
}

/// B5 with a script that removes and makes up to the limit in every tick. Run it in release:
/// `cargo test --release -p sixm-server a_script_at_the_limit -- --ignored --nocapture`
#[test]
#[ignore = "measures time"]
fn a_script_at_the_limit_stays_within_the_tick() {
    let registry = Registry::new();
    let script = format!(
        "local cars = {{}}\n{FILL}\nCreateThread(function()\n    while true do\n        Wait(0)\n\
         for _, car in cars do DeleteEntity(car) end\n{FILL}\n    end\nend)"
    );
    let (mut simulation, joins) = with_script(&registry, "limit", &script);
    let mut bots = [1, 2].map(|session| join(&joins, session, &simulation));
    let (mut took, allocations, live) = on_sim_thread(move || {
        simulation.with_world(Resources::boot);
        for now in 0..100 {
            tick(&mut simulation, &mut bots, now);
        }
        let mut allocations = 0;
        let took: Vec<_> = (100..1_100)
            .map(|now| {
                let began = std::time::Instant::now();
                allocations += tick(&mut simulation, &mut bots, now);
                began.elapsed()
            })
            .collect();
        (took, allocations, simulation.world.world().live_count())
    });
    took.sort_unstable();
    // The times have the two clients in them, so the server alone takes less.
    let p99 = took[took.len() * 99 / 100];
    println!(
        "p50 {:?}, p99 {p99:?}, {} allocations per tick",
        took[took.len() / 2],
        allocations / took.len()
    );
    assert_eq!(live, 258, "the script still runs");
    assert!(p99 <= Duration::from_micros(16_600), "{p99:?}");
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
