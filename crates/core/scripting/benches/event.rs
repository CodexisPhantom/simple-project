//! What it costs to fire a local event and to run its handler, and to check a net event, run its
//! handler and send the answer (scripting.md §4.7, §6 and §10.1).
//!
//! Run with `cargo bench -p sixm-scripting --bench event`. An event over its budget exits non-zero
//! unless `SIXM_BENCH_ALLOW_BUDGET_EXCESS=1` is set, which the CI bench job does.

#[path = "../tests/common/mod.rs"]
mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{declaring, manifest, roomy};
use criterion::Criterion;
use sixm_common::SessionId;
use sixm_scripting::api::*;
use sixm_scripting::{LuaHost, Received, Script};
use sixm_security::{
    Capability, CapabilitySet, EventId, EventSchema, Grant, Limits, ResourceId, Value,
};
use sixm_telemetry::{SystemClock, VirtualClock};

const TICKS: usize = 1001;
const EVENTS: u32 = 64;
const EVENT_BUDGET: Duration = Duration::from_micros(5);

/// A full server of the developer mode, each client with as many net events as it may send.
const CLIENTS: u32 = 8;
const NET_EVENTS: u32 = 64;
const TICKS_PER_S: u32 = 30;
const SECONDS: usize = 101;
/// 2 % of the time scripts have in a second: 4 ms in each tick.
const SECOND_BUDGET: Duration = Duration::from_micros(4_000 * TICKS_PER_S as u64 / 50);
const NET: &str = r#"
    [[events]]
    name = "net:ping"
    direction = "client_to_server"
    rate = 64
    fields = { number = "u32", name = "string:1..32" }

    [[events]]
    name = "net:pong"
    direction = "server_to_client"
    rate = 64
    fields = { number = "u32", name = "string:1..32" }
"#;

struct Nobody;
impl Convars for Nobody {}
impl Entities for Nobody {}
impl Kvp for Nobody {}
impl Players for Nobody {}
impl ServerEntities for Nobody {}
impl StateBags for Nobody {}

/// A host with a thread that fires `EVENTS` events in each tick, for a handler each.
fn host() -> LuaHost {
    let mut host = LuaHost::server(roomy(), Arc::new(SystemClock), Arc::new(Nobody));
    let source = &format!(
        "local payload = {{ lap = 3, name = 'ann' }}
        AddEventHandler('lap', function(it) return it.lap end)
        CreateThread(function()
            while true do
                for _ = 1, {EVENTS} do TriggerEvent('lap', payload) end
                Wait(0)
            end
        end)"
    );
    let file = "bench.lua";
    let started = host.start(
        &manifest("bench"),
        CapabilitySet::default(),
        &[Script { file, source }],
    );
    started.expect("resource");
    // `Wait(0)` is over a microsecond later.
    std::thread::sleep(Duration::from_millis(1));
    assert_eq!(host.tick().threads_resumed, EVENTS + 1);
    host
}

/// Clients whose events a script answers.
struct Net {
    host: LuaHost,
    /// Only the buckets look at the time.
    clock: Arc<VirtualClock>,
    resource: ResourceId,
    payload: Vec<u8>,
}

impl Net {
    fn new() -> Self {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let mut host = LuaHost::server(roomy(), clock.clone(), Arc::new(Nobody));
        let source = "RegisterNetEvent('net:ping')
            AddEventHandler('net:ping', function(it, source)
                TriggerClientEvent('net:pong', source, { number = it.number, name = it.name })
            end)";
        let file = "bench.lua";
        let grants = CapabilitySet::from_iter([Grant::Capability(Capability::NetTrigger)]);
        let manifest = declaring("net", NET);
        let started = host.start(&manifest, grants, &[Script { file, source }]);
        let resource = started.expect("resource");
        (0..CLIENTS).for_each(|client| host.join(SessionId(client)));

        let ping = manifest.events[0].declaration().expect("a declaration");
        let ping = EventSchema::declare(ping, &Limits::default()).expect("a schema");
        let payload = ping.encode(&[("number", Value::Int(7)), ("name", Value::Text("ann"))]);
        let payload = payload.expect("it fits").as_bytes().to_vec();
        Self {
            host,
            clock,
            resource,
            payload,
        }
    }

    /// All that the clients may send in a second, spread over its ticks.
    fn second(&mut self) -> usize {
        let mut answers = 0;
        for tick in 0..TICKS_PER_S {
            // Rounded up, or the buckets miss a part of an event.
            self.clock.advance(1_000_000 / i64::from(TICKS_PER_S) + 1);
            let due = |tick| tick * CLIENTS * NET_EVENTS / TICKS_PER_S;
            for event in due(tick)..due(tick + 1) {
                let client = SessionId(event % CLIENTS);
                let received =
                    (self.host).receive(client, self.resource, EventId(0), &self.payload);
                assert_eq!(received, Received::Delivered);
            }
            self.host.tick();
            answers += self.host.take_outgoing().len();
        }
        answers
    }
}

fn net_round_trip() {
    let mut net = Net::new();
    let _told_of_the_resource = net.second();
    let events = CLIENTS * NET_EVENTS;
    let seconds = (0..SECONDS).map(|_| {
        let started = Instant::now();
        let answers = net.second();
        let took = started.elapsed();
        assert_eq!(answers, events as usize);
        took
    });
    let mut seconds: Vec<_> = seconds.collect();
    seconds.sort_unstable();
    let second = seconds[SECONDS / 2];
    report("event/net_round_trip", second / events, EVENT_BUDGET);
    report("event/net_512_in_a_second", second, SECOND_BUDGET);
}

fn report(name: &str, took: Duration, budget: Duration) {
    println!("{name}: {took:?} (budget: <= {budget:?})");
    let is_lenient = std::env::var("SIXM_BENCH_ALLOW_BUDGET_EXCESS").is_ok_and(|it| it == "1");
    if took > budget && !is_lenient {
        eprintln!("{name} is over its budget");
        std::process::exit(1);
    }
}

fn main() {
    if std::env::args().any(|arg| arg == "--bench") {
        let mut host = host();
        let times = (0..TICKS).map(|_| {
            let started = Instant::now();
            let report = host.tick();
            let took = started.elapsed();
            assert_eq!(report.threads_resumed, EVENTS + 1);
            took
        });
        let mut times: Vec<_> = times.collect();
        times.sort_unstable();
        let one = times[TICKS / 2] / EVENTS;
        report("event/dispatch_local", one, EVENT_BUDGET);
        net_round_trip();
    }

    let mut criterion = Criterion::default().configure_from_args();
    let mut host = host();
    criterion.bench_function("event/dispatch_64", |b| b.iter(|| host.tick()));
    let mut net = Net::new();
    criterion.bench_function("event/net_512", |b| b.iter(|| net.second()));
    criterion.final_summary();
}
