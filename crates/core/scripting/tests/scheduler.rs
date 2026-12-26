//! Threads, `Wait` and timeouts (scripting.md §4.5). Time is a clock that goes on when told, so each
//! tick is at a known moment.

mod common;

use std::sync::{Arc, Mutex};

use common::{manifest, roomy};
use sixm_scripting::api::*;
use sixm_scripting::{Config, Error, ErrorKind, LuaHost, Script, TickReport};
use sixm_security::ResourceId;
use sixm_security::capability::{Capability, CapabilitySet, Grant};
use sixm_telemetry::VirtualClock;

/// Notes what scripts say with `DeleteResourceKvp`.
#[derive(Default)]
struct Said(Mutex<Vec<String>>);

impl Kvp for Said {
    fn delete(&self, _: &Caller, key: &str) -> HostResult<()> {
        self.0.lock().expect("said").push(key.to_owned());
        Ok(())
    }
}
impl Convars for Said {}
impl Entities for Said {}
impl Players for Said {}
impl ServerEntities for Said {}

fn may_say() -> CapabilitySet {
    CapabilitySet::from_iter([Grant::Capability(Capability::KvpWrite)])
}

struct Server {
    host: LuaHost,
    clock: Arc<VirtualClock>,
    said: Arc<Said>,
}

impl Server {
    fn new() -> Self {
        Self::with(roomy())
    }

    fn with(config: Config) -> Self {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let said = Arc::new(Said::default());
        let host = LuaHost::server(config, clock.clone(), said.clone());
        Self { host, clock, said }
    }

    fn try_start(&mut self, name: &str, source: &str) -> Result<ResourceId, Error> {
        let file = "server/main.lua";
        let scripts = [Script { file, source }];
        self.host.start(&manifest(name), may_say(), &scripts)
    }

    fn start(&mut self, name: &str, source: &str) -> ResourceId {
        let started = self.try_start(name, source);
        started.unwrap_or_else(|error| panic!("{error}"))
    }

    /// Goes on by `ms`, ticks, and returns what was said.
    fn tick(&mut self, ms: i64) -> Vec<String> {
        self.ticked(ms).1
    }

    fn ticked(&mut self, ms: i64) -> (TickReport, Vec<String>) {
        self.clock.advance(ms * 1000);
        let report = self.host.tick();
        (report, self.taken())
    }

    fn taken(&self) -> Vec<String> {
        std::mem::take(&mut *self.said.0.lock().expect("said"))
    }
}

const NOTHING: [&str; 0] = [];

#[test]
fn a_thread_starts_in_the_next_tick_and_goes_on_after_its_wait() {
    let mut server = Server::new();
    server.start(
        "races",
        "CreateThread(function()
            DeleteResourceKvp('first')
            Wait(100)
            DeleteResourceKvp('second')
        end)
        DeleteResourceKvp('main')",
    );
    assert_eq!(server.taken(), ["main"]);
    assert_eq!(server.tick(33), ["first"]);
    for _ in 0..3 {
        assert_eq!(server.tick(33), NOTHING);
    }
    assert_eq!(server.tick(33), ["second"], "after 132 ms, not after 99");
    assert_eq!(server.ticked(33).0.threads_resumed, 0, "it is over");
}

#[test]
fn a_wait_of_zero_is_the_next_tick_and_never_this_one() {
    let mut server = Server::new();
    server.start(
        "races",
        "CreateThread(function() while true do DeleteResourceKvp('wait') Wait(0) end end)
        CreateThread(function() while true do DeleteResourceKvp('yield') coroutine.yield() end end)",
    );
    for _ in 0..3 {
        let (report, said) = server.ticked(1);
        assert_eq!(said, ["wait", "yield"]);
        assert_eq!((report.threads_resumed, report.threads_killed), (2, 0));
    }
    // Not even when no time went by.
    assert_eq!(server.tick(0), NOTHING);
}

#[test]
fn who_is_due_first_is_first_and_then_who_was_made_first() {
    let mut server = Server::new();
    let source = |name: &str| {
        format!(
            "for index, wait in {{ 30, 10, 20, 10 }} do
                CreateThread(function() Wait(wait) DeleteResourceKvp('{name}' .. index) end)
            end"
        )
    };
    server.start("races", &source("races"));
    server.start("garage", &source("garage"));
    assert_eq!(server.tick(1), NOTHING);
    let order = [
        "races2", "races4", "garage2", "garage4", "races3", "garage3", "races1", "garage1",
    ];
    assert_eq!(server.tick(50), order);
}

#[test]
fn a_timeout_runs_once_unless_it_is_cleared() {
    let mut server = Server::new();
    server.start(
        "races",
        "local lost = SetTimeout(20, function() DeleteResourceKvp('lost') end)
        local late = SetTimeout(40, function() DeleteResourceKvp('late') end)
        SetTimeout(20, function()
            DeleteResourceKvp('timeout')
            ClearTimeout(late)
            Wait(5)
            DeleteResourceKvp('it can wait')
        end)
        ClearTimeout(lost)
        ClearTimeout(lost)
        ClearTimeout(12345)",
    );
    assert_eq!(server.tick(10), NOTHING);
    // Both are due in this tick, and the first one takes the second one back.
    assert_eq!(server.tick(40), ["timeout"]);
    assert_eq!(server.tick(10), ["it can wait"]);
    assert_eq!(server.tick(100), NOTHING);
    assert_eq!(server.host.take_errors(), []);
}

#[test]
fn nobody_clears_the_timeout_of_another_resource() {
    let mut server = Server::new();
    server.start(
        "races",
        "SetTimeout(1, function() DeleteResourceKvp('races') end)",
    );
    server.start("garage", "for timer = 1, 100 do ClearTimeout(timer) end");
    assert_eq!(server.tick(2), ["races"]);
}

#[test]
fn wait_outside_a_thread_is_an_error_that_says_so() {
    let mut server = Server::new();
    let error = server
        .try_start("races", "\nWait(10)")
        .expect_err("no thread");
    let Error::Script(error) = error else {
        panic!("{error}");
    };
    let message = "invalid-argument: Wait works in a thread only; make one with CreateThread";
    assert_eq!((&*error.message, error.line), (message, 2));
    assert_eq!(server.host.take_errors(), [*error]);
    // In a coroutine of a thread, a yield would go to the thread and not to the host.
    server.start(
        "races",
        "CreateThread(function()
            local inner = coroutine.create(function() Wait(10) end)
            local is_done, why = coroutine.resume(inner)
            assert(not is_done and string.find(why, 'Wait works in a thread only', 1, true))
            pcall(Wait, 5)
            DeleteResourceKvp('done')
        end)",
    );
    assert_eq!(server.tick(1), NOTHING);
    assert_eq!(server.tick(5), ["done"]);
    assert_eq!(server.host.take_errors(), []);
}

#[test]
fn a_thread_that_fails_is_over_and_the_others_go_on() {
    let mut server = Server::new();
    server.start(
        "races",
        "CreateThread(function()
            Wait(0)
            error('broken')
        end)
        CreateThread(function() while true do DeleteResourceKvp('alive') Wait(0) end end)",
    );
    assert_eq!(server.tick(1), ["alive"]);
    let (report, said) = server.ticked(1);
    assert_eq!(said, ["alive"]);
    assert_eq!((report.threads_resumed, report.threads_killed), (2, 1));
    let errors = server.host.take_errors();
    assert_eq!(errors.len(), 1);
    let error = &errors[0];
    assert_eq!((&*error.file, error.line), ("server/main.lua", 3));
    assert_eq!(
        (error.kind, &*error.message),
        (ErrorKind::Runtime, "broken")
    );
    assert_eq!(server.ticked(1).0.threads_resumed, 1);
    assert_eq!(server.host.take_errors(), []);
}

#[test]
fn a_resource_that_stops_leaves_nothing_in_the_queue() {
    let mut server = Server::new();
    let source = "CreateThread(function() while true do DeleteResourceKvp('alive') Wait(0) end end)
        SetTimeout(0, function() DeleteResourceKvp('timeout') end)";
    let id = server.start("races", source);
    server.start(
        "garage",
        "CreateThread(function() DeleteResourceKvp('garage') end)",
    );
    assert!(server.host.stop(id));
    assert_eq!(server.tick(1), ["garage"]);
    // A start that fails takes back what it had made.
    let failed = server.try_start("races", &format!("{source}\nerror('no')"));
    assert!(matches!(failed, Err(Error::Script(_))));
    assert_eq!(server.ticked(1).0.threads_resumed, 0);
}

#[test]
fn a_resource_has_the_threads_of_the_operator_and_1024_timeouts() {
    let mut server = Server::with(limit(64));
    // The file itself is one while it runs.
    server.start(
        "races",
        "for _ = 1, 63 do CreateThread(function() Wait(1000) end) end
        local is_done, why = pcall(CreateThread, function() end)
        assert(not is_done)
        assert(string.find(why, 'budget-exceeded: too many coroutines: 64 are alive', 1, true), why)
        for _ = 1, 1024 do SetTimeout(1000, function() end) end
        is_done, why = pcall(SetTimeout, 1000, function() end)
        assert(string.find(why, 'budget-exceeded: 1024 timeouts are open', 1, true), why)",
    );
    assert_eq!(server.ticked(1).0.threads_resumed, 63);
    assert_eq!(server.ticked(1100).0.threads_resumed, 63 + 1024);
    assert_eq!(server.host.take_errors(), []);
}

/// What fired or was cleared makes room for another timeout.
#[test]
fn a_timeout_that_is_over_is_not_open() {
    let mut server = Server::new();
    server.start(
        "races",
        "local function fill(ms)
            local made = {}
            while true do
                local is_done, id = pcall(SetTimeout, ms, function() end)
                if not is_done then return made end
                table.insert(made, id)
            end
        end
        local made = fill(100)
        assert(#made == 1024)
        for index = 1, 10 do ClearTimeout(made[index]) ClearTimeout(made[index]) end
        assert(#fill(100) == 10)
        CreateThread(function() Wait(1000) DeleteResourceKvp(tostring(#fill(100))) end)",
    );
    assert_eq!(server.ticked(1).0.threads_resumed, 1);
    assert_eq!(server.ticked(200).0.threads_resumed, 1024);
    assert_eq!(server.tick(1000), ["1024"]);
    assert_eq!(errors(&mut server), NOTHING);
}

fn limit(threads: u32) -> Config {
    Config {
        max_threads_server: threads,
        ..roomy()
    }
}

/// The messages of the errors since the last call.
fn errors(server: &mut Server) -> Vec<String> {
    let errors = server.host.take_errors();
    errors.into_iter().map(|error| error.message).collect()
}

#[test]
fn what_finds_no_coroutine_is_told_once_with_its_number_and_the_script_goes_on() {
    let mut server = Server::with(limit(8));
    server.start(
        "races",
        "AddEventHandler('go', function(it) DeleteResourceKvp(it.n) Wait(1000) end)
        local function all(n)
            for _ = 1, 100 do TriggerEvent('go', { n = n }) end
        end
        all('first')
        SetTimeout(100, function() all('second') end)
        SetTimeout(2000, function() all('third') end)",
    );
    // Eight handlers wait in eight coroutines, and each of the others is one of the number.
    assert_eq!(server.tick(1), ["first"; 8]);
    let told = errors(&mut server);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("92 runs of handlers"), "{told:?}");
    assert!(told[0].contains("[resources] max_threads"), "{told:?}");

    // Nothing has ended: the timeout that would fire more finds no room itself.
    assert_eq!(server.tick(200), NOTHING);
    assert_eq!(errors(&mut server), NOTHING, "not before ten seconds");

    // What waited is over, and the script goes on.
    assert_eq!(server.tick(1000), NOTHING);
    assert_eq!(server.tick(1000), ["third"; 8]);
    assert_eq!(errors(&mut server), NOTHING);

    server.tick(20_000);
    let told = errors(&mut server);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("93 runs"), "{told:?}");
}

/// A queue for a turn is as long as the coroutines the operator allows, and 1024 at least.
#[test]
fn more_coroutines_let_more_handlers_wait_for_their_turn() {
    let mut server = Server::with(limit(2000));
    server.start(
        "races",
        "local ran = 0
        AddEventHandler('go', function() ran += 1 if ran == 1500 then DeleteResourceKvp('all') end end)
        for _ = 1, 1500 do TriggerEvent('go') end",
    );
    assert_eq!(server.tick(1), ["all"]);
}

/// The limit on coroutines takes nothing from the rules that stop a resource.
#[test]
fn a_resource_at_its_limit_is_still_stopped_when_it_overruns() {
    let said = Arc::new(Said::default());
    let mut host = LuaHost::server(limit(8), common::Looks::new(10, 10), said);
    let source = "AddEventHandler('go', function() Wait(60000) end)
        for _ = 1, 5 do CreateThread(function() Wait(0) while true do end end) end
        for _ = 1, 20 do TriggerEvent('go') end";
    let file = "server/main.lua";
    let scripts = [Script { file, source }];
    let id = host.start(&manifest("races"), may_say(), &scripts);
    let id = id.expect("resource");
    for _ in 0..30 {
        host.tick();
    }
    assert!(host.vm(id).is_none(), "it is still there");
}

#[test]
fn a_loop_without_a_wait_ends_and_the_fifth_stops_the_resource() {
    let said = Arc::new(Said::default());
    // With a real clock, a computer that is busy ends the thread that starts the loops.
    let mut host = LuaHost::server(Config::default(), common::Looks::new(10, 10), said.clone());
    let source = "CreateThread(function()
        for _ = 1, 9 do CreateThread(function() while true do end end) Wait(0) end
    end)";
    let file = "server/main.lua";
    let scripts = [Script { file, source }];
    let id = host.start(&manifest("races"), may_say(), &scripts);
    let id = id.expect("resource");
    let mut ticks = 0;
    while host.vm(id).is_some() {
        host.tick();
        ticks += 1;
        assert!(ticks < 30, "it is still there");
    }
    let errors = host.take_errors();
    assert_eq!(errors.len(), 5);
    for error in errors {
        assert_eq!((error.kind, error.line), (ErrorKind::Budget, 2), "{error}");
    }
    assert_eq!(host.tick().threads_resumed, 0);
}

#[test]
fn a_tick_without_time_leaves_nobody_behind_and_kills_nobody() {
    let said = Arc::new(Said::default());
    // Each look at the clock takes 10 µs, and a thread takes several of them: some start when the
    // slice has less left than they need.
    let config = Config {
        slice_server: std::time::Duration::from_micros(500),
        ..Config::default()
    };
    let mut host = LuaHost::server(config, common::Looks::new(10, 10), said.clone());
    let source = "for index = 1, 20 do
        CreateThread(function()
            while true do
                for _ = 1, 40 do end
                DeleteResourceKvp(tostring(index))
                Wait(0)
            end
        end)
    end";
    let file = "server/main.lua";
    let scripts = [Script { file, source }];
    let started = host.start(&manifest("races"), may_say(), &scripts);
    started.expect("resource");
    let mut last = [0; 20];
    for tick in 1..=60 {
        let report = host.tick();
        assert_eq!((report.threads_killed, host.take_errors()), (0, vec![]));
        assert!(report.shortfall.is_some());
        let said = std::mem::take(&mut *said.0.lock().expect("said"));
        assert!((2..10).contains(&said.len()), "{said:?}");
        for index in said {
            let index: usize = index.parse().expect("number");
            last[index - 1] = tick;
        }
        // At two or more per tick, everyone has a turn in ten ticks, and ties go to the older one.
        assert!(
            last.iter().all(|it| tick - it <= 20),
            "tick {tick}: {last:?}"
        );
    }
}
