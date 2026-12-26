//! A script that does not come to an end by itself (scripting.md §4.4).

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use common::{Looks, manifest, run, with_clock};
use sixm_resources::ResourceName;
use sixm_scripting::api::{Convars, Entities, Players, Ui};
use sixm_scripting::{Config, Error, ErrorKind, LuaHost, Outcome, Script, TickBudget, Vm};
use sixm_security::CapabilitySet;
use sixm_security::capability::Side;
use sixm_telemetry::{Clock, MonotonicUs};

/// A clock on which a microsecond passes at each look. From one of them on, a second has passed in
/// which the thread had no processor.
struct Paused {
    looks: AtomicI64,
    at: i64,
    /// The processor time of the thread stands still.
    stands: bool,
}

impl Paused {
    fn new(at: i64, stands: bool) -> Arc<Self> {
        let looks = AtomicI64::new(0);
        Arc::new(Self { looks, at, stands })
    }

    fn looks(&self) -> i64 {
        self.looks.load(Ordering::Relaxed)
    }
}

impl Clock for Paused {
    fn monotonic_us(&self) -> MonotonicUs {
        let look = self.looks.fetch_add(1, Ordering::Relaxed) + 1;
        MonotonicUs(look + if look < self.at { 0 } else { 1_000_000 })
    }

    fn unix_ms(&self) -> i64 {
        0
    }

    fn thread_cpu_us(&self) -> Option<i64> {
        Some(if self.stands { 0 } else { self.looks() })
    }
}

fn half_a_millisecond(clock: Arc<Paused>) -> Vm {
    let config = Config {
        cpu_deadline_server: Duration::from_micros(500),
        ..Config::default()
    };
    with_clock(&config, clock)
}

#[test]
fn a_pause_of_the_thread_is_not_time_of_the_script() {
    let clock = Paused::new(20, false);
    let vm = half_a_millisecond(clock.clone());
    run(&vm, 1, "local n = 0 for i = 1, 1000 do n = n + i end").expect("it did nothing wrong");
    assert!(clock.looks() > 100, "the pause was not inside");

    // An endless one still ends, once it has used its time.
    let clock = Paused::new(20, false);
    let vm = half_a_millisecond(clock.clone());
    let error = run(&vm, 1, "while true do end").expect_err("endless");
    assert_eq!(error.kind, ErrorKind::Budget);
    assert!((450..600).contains(&clock.looks()), "{}", clock.looks());
}

#[test]
fn an_endless_loop_ends_where_the_processor_time_stands_still() {
    let vm = half_a_millisecond(Paused::new(20, true));
    let error = run(&vm, 1, "while true do end").expect_err("endless");
    assert_eq!(error.kind, ErrorKind::Budget);
}

/// A script may run for 50 looks at the clock.
fn five_ms() -> Vm {
    let config = Config {
        cpu_deadline_server: Duration::from_millis(5),
        ..Config::default()
    };
    with_clock(&config, Looks::new(100, 100))
}

#[test]
fn an_endless_loop_ends_and_says_where() {
    let vm = five_ms();
    let source = "local n = 0\nlocal function spin()\n  while true do n = n + 1 end\nend\nspin()";
    let error = run(&vm, 1, source).expect_err("endless");
    assert_eq!(error.kind, ErrorKind::Budget);
    assert_eq!((&*error.file, error.line), ("server/main.lua", 3));
    assert!(error.message.contains("(5ms per tick)"), "{error}");
    let trace = &error.trace;
    assert!(trace.contains("server/main.lua:3  ") && trace.contains("server/main.lua:5  "));

    // The next tick has a budget of its own.
    run(&vm, 2, "for _ = 1, 100 do end").expect("a short one");
    for tick in 3..6 {
        run(&vm, tick, source).expect_err("endless");
        assert!(!vm.is_hopeless());
    }
    run(&vm, 30, source).expect_err("endless");
    assert!(vm.is_hopeless(), "the fifth in 30 ticks");
}

/// Every way a script could hold on to a spent budget.
#[test]
fn nothing_catches_a_spent_budget() {
    for source in [
        "while true do pcall(function() while true do end end) end",
        "while true do xpcall(function() while true do end end, function() while true do end end) end",
        "local function f() pcall(f) while true do end end f()",
        "coroutine.wrap(function() while true do end end)()",
        "while true do coroutine.resume(coroutine.create(function() while true do end end)) end",
        "while true do pcall(coroutine.wrap(function() pcall(error) while true do end end)) end",
        "local t = setmetatable({}, { __index = function(t, k) return t[k + 1] end }) \
         while true do pcall(function() return t[1] end) end",
        "table.sort({ 3, 1, 2 }, function() while true do end end)",
        "string.gsub('x', '.', function() while true do end end)",
        "('a'):rep(1048576):find('.-b')",
        "('a'):rep(1048576):gsub('.-.-.-b', '')",
        "for _ in ('a'):rep(1048576):gmatch('.-.-b') do end",
        "while true do pcall(string.find, ('a'):rep(1048576), '.-.-.-b') end",
        "while true do load('while true do end')() end",
        "print(setmetatable({}, { __tostring = function() while true do end end }))",
        "error(setmetatable({}, { __tostring = function() while true do end end }))",
    ] {
        let vm = five_ms();
        let error = run(&vm, 1, source).expect_err(source);
        let is_plain_error = source.starts_with("error(");
        assert!(
            error.kind == ErrorKind::Budget || is_plain_error,
            "{source}: {error}"
        );
        run(&vm, 2, "assert(1 + 1 == 2)").expect("the state is still good");
    }
}

#[test]
fn the_slice_ends_the_tick_and_not_the_tick_the_slice() {
    let config = Config::default();
    let clock = Looks::new(10, 10);
    let names = [
        "races", "garage", "bank", "police", "chat", "radio", "map", "shop",
    ];
    let vms = names.iter().chain(&["late", "later", "last"]).map(|name| {
        let name = ResourceName::parse(name).expect("name");
        Vm::new(&name, Side::Client, &config, clock.clone()).expect("state")
    });
    let vms: Vec<_> = vms.collect();
    let mut tick = TickBudget::new(1, config.slice(Side::Client));
    let mut deferred = 0;
    for vm in &vms {
        match vm.run(&mut tick, "client/main.lua", "while true do end") {
            Ok(outcome) => deferred += u32::from(outcome == Outcome::Deferred),
            Err(error) => assert_eq!(error.kind, ErrorKind::Budget),
        }
    }
    let report = tick.finish();
    assert!(deferred >= 3, "each of the others took its 0.05 ms");
    assert_eq!(report.threads_resumed + deferred, 11);
    assert_eq!(report.threads_killed, report.threads_resumed);
    let shortfall = report.shortfall.expect("three were still due");
    assert_eq!(report.cpu, config.slice_client + shortfall);
}

#[test]
fn a_long_file_gets_its_time_after_the_compiler_had_its_own() {
    let config = Config::default();
    // The compiler takes 10 ms, and a script gets 0.5.
    let vm = with_clock(&config, Looks::new(10_000, 10));
    let mut tick = TickBudget::new(1, Duration::from_millis(4));
    let outcome = vm.run(&mut tick, "server/main.lua", "for _ = 1, 100 do end");
    assert_eq!(outcome, Ok(Outcome::Finished));
    assert!(tick.finish().cpu > Duration::from_millis(10), "it counts");
}

struct Nobody;
impl Convars for Nobody {}
impl Entities for Nobody {}
impl Players for Nobody {}
impl Ui for Nobody {}

/// A script that starts makes its threads and handlers, which takes longer than any tick after it.
#[test]
fn a_start_has_the_whole_slice() {
    // 5 looks at the clock for a tick of a resource, and 40 for its start.
    let mut host = LuaHost::client(Config::default(), Looks::new(10, 10), Arc::new(Nobody));
    let mut start = |turns: &str| {
        let source = format!("for _ = 1, {turns} do end");
        let (file, source) = ("client/main.lua", &source);
        let scripts = [Script { file, source }];
        host.start(&manifest("races"), CapabilitySet::default(), &scripts)
    };
    start("200").expect("25 looks");
    let Err(Error::Script(error)) = start("math.huge") else {
        panic!("it does not end");
    };
    assert_eq!(error.kind, ErrorKind::Budget);
    assert!(error.message.contains("(400µs to start)"), "{error}");
}
