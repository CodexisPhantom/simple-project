//! What it costs to fire a local event and to run its handler (scripting.md §4.7 and §6).
//!
//! Run with `cargo bench -p sixm-scripting --bench event`. An event over its budget exits non-zero
//! unless `SIXM_BENCH_ALLOW_BUDGET_EXCESS=1` is set, which the CI bench job does.

#[path = "../tests/common/mod.rs"]
mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::roomy;
use criterion::Criterion;
use sixm_resources::ResourceName;
use sixm_scripting::api::*;
use sixm_scripting::{LuaHost, Script};
use sixm_security::CapabilitySet;
use sixm_telemetry::SystemClock;

const TICKS: usize = 1001;
const EVENTS: u32 = 64;
const EVENT_BUDGET: Duration = Duration::from_micros(5);

struct Nobody;
impl Commands for Nobody {}
impl Convars for Nobody {}
impl Entities for Nobody {}
impl Events for Nobody {}
impl Exports for Nobody {}
impl Kvp for Nobody {}
impl Players for Nobody {}
impl Resources for Nobody {}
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
    let name = ResourceName::parse("bench").expect("name");
    let started = host.start(&name, CapabilitySet::default(), &[Script { file, source }]);
    started.expect("resource");
    // `Wait(0)` is over a microsecond later.
    std::thread::sleep(Duration::from_millis(1));
    assert_eq!(host.tick().threads_resumed, EVENTS + 1);
    host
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
        println!("event/dispatch_local: {one:?} (budget: <= {EVENT_BUDGET:?})");
        let is_lenient = std::env::var("SIXM_BENCH_ALLOW_BUDGET_EXCESS").is_ok_and(|it| it == "1");
        if one > EVENT_BUDGET && !is_lenient {
            eprintln!("event/dispatch_local is over its budget");
            std::process::exit(1);
        }
    }

    let mut criterion = Criterion::default().configure_from_args();
    let mut host = host();
    criterion.bench_function("event/dispatch_64", |b| b.iter(|| host.tick()));
    criterion.final_summary();
}
