//! Local events: who hears them, and when (scripting.md §4.7).

mod common;

use std::sync::Arc;

use common::{Lines, manifest, roomy};
use sixm_scripting::api::*;
use sixm_scripting::{Config, Error, ErrorKind, LuaHost, Script};
use sixm_security::{CapabilitySet, ResourceId};
use sixm_telemetry::VirtualClock;

struct Nobody;
impl Convars for Nobody {}
impl Entities for Nobody {}
impl Kvp for Nobody {}
impl Players for Nobody {}
impl ServerEntities for Nobody {}

/// A host whose scripts talk with `print`.
struct Server {
    host: LuaHost,
    clock: Arc<VirtualClock>,
    lines: Lines,
}

impl Server {
    fn new() -> Self {
        Self::with(roomy())
    }

    fn with(config: Config) -> Self {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let host = LuaHost::server(config, clock.clone(), Arc::new(Nobody));
        let lines = Lines::default();
        Self { host, clock, lines }
    }

    fn try_start(&mut self, name: &str, source: &str) -> Result<ResourceId, Error> {
        let file = "server/main.lua";
        let scripts = [Script { file, source }];
        let host = &mut self.host;
        tracing::subscriber::with_default(self.lines.clone(), || {
            host.start(&manifest(name), CapabilitySet::default(), &scripts)
        })
    }

    fn start(&mut self, name: &str, source: &str) -> ResourceId {
        let started = self.try_start(name, source);
        started.unwrap_or_else(|error| panic!("{error}"))
    }

    /// Goes on by a millisecond, ticks, and returns what was printed: `<resource>: <line>`.
    fn tick(&mut self) -> Vec<String> {
        self.clock.advance(1000);
        let host = &mut self.host;
        tracing::subscriber::with_default(self.lines.clone(), || host.tick());
        let lines = self.lines.taken().into_iter();
        let lines = lines.filter_map(|line| {
            let line = line.strip_prefix("INFO ")?;
            let (text, resource) = line.rsplit_once(" resource=")?;
            Some(format!("{resource}: {text}"))
        });
        lines.collect()
    }
}

const NOTHING: [&str; 0] = [];

#[test]
fn every_handler_hears_an_event_in_the_order_they_came() {
    let mut server = Server::new();
    let id = server.start(
        "races",
        "AddEventHandler('go', function(it) print('one', it.lap) it.lap = 9 end)
        AddEventHandler('go', function(it) print('two', it.lap) end)
        AddEventHandler('stop', function(it) print('never') end)
        AddEventHandler('bare', function(it) print(type(it), next(it)) end)
        CreateThread(function()
            TriggerEvent('go', { lap = 3 })
            TriggerEvent('bare')
            print('after')
        end)",
    );
    assert_eq!(server.host.event_handlers(id), 4);
    // In the tick it is fired in, after the thread that fired it. Each has a table of its own.
    let expected = ["after", "one\t3", "two\t3", "table\tnil"];
    assert_eq!(server.tick(), expected.map(|it| format!("races: {it}")));
    assert_eq!(server.tick(), NOTHING);
}

#[test]
fn a_handler_may_wait() {
    let mut server = Server::new();
    server.start(
        "races",
        "AddEventHandler('go', function() print('ready') Wait(0) print('go') end)
        TriggerEvent('go')",
    );
    assert_eq!(server.tick(), ["races: ready"]);
    assert_eq!(server.tick(), ["races: go"]);
    assert_eq!(server.tick(), NOTHING);
}

#[test]
fn a_handler_that_goes_misses_only_later_events() {
    let mut server = Server::new();
    let id = server.start(
        "races",
        "local second
        AddEventHandler('go', function() print('first') RemoveEventHandler(second) end)
        second = AddEventHandler('go', function() print('second') end)
        TriggerEvent('go')
        CreateThread(function() Wait(0) RemoveEventHandler(second) end)",
    );
    assert_eq!(server.tick(), ["races: first", "races: second"]);
    assert_eq!(server.host.event_handlers(id), 1);
    server.tick();
    let errors = server.host.take_errors();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].message.contains("there is no handler 2"));
}

#[test]
fn a_handler_that_fails_does_not_stop_the_next() {
    let mut server = Server::new();
    server.start(
        "races",
        "AddEventHandler('go', function()
            error('no fuel')
        end)
        AddEventHandler('go', function() print('still here') end)
        TriggerEvent('go')",
    );
    assert_eq!(server.tick(), ["races: still here"]);
    let errors = server.host.take_errors();
    let [error] = &errors[..] else {
        panic!("{errors:?}");
    };
    assert_eq!(error.kind, ErrorKind::Runtime);
    assert_eq!((&*error.file, error.line), ("server/main.lua", 2));
    assert_eq!(error.message, "no fuel");
}

#[test]
fn an_event_stays_in_its_resource() {
    let mut server = Server::new();
    let listens = "AddEventHandler('go', function() print('heard') end)";
    server.start("garage", listens);
    server.start("races", &format!("{listens} TriggerEvent('go')"));
    assert_eq!(server.tick(), ["races: heard"]);
}

#[test]
fn an_event_nobody_hears_is_nothing() {
    let mut server = Server::new();
    let id = server.start("races", "for _ = 1, 5000 do TriggerEvent('go') end");
    assert_eq!(server.host.event_handlers(id), 0);
    server.clock.advance(1000);
    assert_eq!(server.host.tick().threads_resumed, 0);
}

#[test]
fn a_thousand_events_leave_nothing_behind() {
    let mut server = Server::new();
    let id = server.start(
        "races",
        "AddEventHandler('go', function(it) laps = it.lap end)
        AddEventHandler('once', function() end)
        CreateThread(function()
            while true do
                for lap = 1, 100 do TriggerEvent('go', { lap = lap }) end
                RemoveEventHandler(AddEventHandler('once', function() end))
                Wait(0)
            end
        end)",
    );
    let mut used = Vec::new();
    for _ in 0..12 {
        server.clock.advance(1000);
        assert_eq!(server.host.tick().threads_resumed, 101);
        assert_eq!(server.host.event_handlers(id), 2);
        let vm = server.host.vm(id).expect("it runs");
        vm.lua().gc_collect().expect("collected");
        used.push(vm.used_memory());
    }
    // Luau halves and doubles its own tables. A hundred bytes per event would be 100 kB.
    let (after_two, last) = (used[1], used[11]);
    assert!(last <= after_two + (32 << 10), "{used:?}");
}

#[test]
fn a_resource_has_1024_handlers_and_as_many_waiting_runs() {
    // With few coroutines: as many as these may wait for their turn, and 1024 at least.
    let mut server = Server::with(Config {
        max_threads_server: 64,
        ..roomy()
    });
    let id = server.start(
        "races",
        "local function refused(why, ...)
            local ok, error = pcall(...)
            assert(not ok and string.find(error, why, 1, true), error)
        end
        local nothing = function() end
        for _ = 1, 1024 do AddEventHandler('go', nothing) end
        refused('budget-exceeded: 1024 handlers', AddEventHandler, 'go', nothing)
        TriggerEvent('go')
        refused('budget-exceeded: 1024 handlers wait', TriggerEvent, 'go')
        refused('longer than 64 bytes', AddEventHandler, string.rep('x', 65), nothing)
        refused('has an event already', AddEventHandler, 'go', 1)
        refused('there is no handler 5000', RemoveEventHandler, 5000)
        refused('takes what AddEventHandler answered', RemoveEventHandler, nothing)",
    );
    assert_eq!(server.host.event_handlers(id), 1024);
    server.clock.advance(1000);
    assert_eq!(server.host.tick().threads_resumed, 1024);
    assert!(server.host.take_errors().is_empty());
}

/// A chain without an end takes what is left of each slice, and no turn of anybody else.
#[test]
fn an_event_that_fires_itself_does_not_starve_the_others() {
    let mut config = roomy();
    // Each look at this clock takes 10 µs, so the slice is over after some handlers.
    config.slice_server = std::time::Duration::from_millis(1);
    let host = LuaHost::server(config, common::Looks::new(10, 10), Arc::new(Nobody));
    let mut server = Server {
        host,
        ..Server::new()
    };
    let chain = "AddEventHandler('go', function() TriggerEvent('go') end) TriggerEvent('go')";
    server.start("chain", chain);
    server.start(
        "races",
        "CreateThread(function() while true do print('here') Wait(0) end end)",
    );
    for _ in 0..5 {
        assert_eq!(server.tick(), ["races: here"]);
    }
    assert!(server.host.tick().shortfall.is_some());
}

#[test]
fn the_others_hear_that_a_resource_starts_and_stops() {
    let mut server = Server::new();
    let watch = "for _, event in { 'onResourceStart', 'onResourceStop' } do
        AddEventHandler(event, function(it) print(event, it.resource) end)
    end";
    server.start("watch", watch);
    assert_eq!(server.tick(), NOTHING, "not of its own start");
    let races = server.start("races", watch);
    assert_eq!(server.tick(), ["watch: onResourceStart\traces"]);
    assert!(server.host.stop(races));
    assert_eq!(server.host.event_handlers(races), 0);
    assert_eq!(server.tick(), ["watch: onResourceStop\traces"]);
    assert!(!server.host.stop(races));
    assert!(server.try_start("broken", "error('no')").is_err());
    assert_eq!(server.tick(), NOTHING, "it never ran");
}
