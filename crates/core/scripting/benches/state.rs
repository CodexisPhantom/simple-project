//! What state bags cost: a script that reads and writes a key, and the pass of a tick over the bags
//! that changed (scripting.md §6, steps 13 and 14).
//!
//! Run with `cargo bench -p sixm-scripting --bench state`. One over its budget exits non-zero unless
//! `SIXM_BENCH_ALLOW_BUDGET_EXCESS=1` is set, which the CI bench job does.

#[path = "../tests/common/mod.rs"]
mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{manifest, roomy};
use criterion::Criterion;
use sixm_common::{EntityId, SessionId};
use sixm_scripting::api::*;
use sixm_scripting::{LuaHost, Script};
use sixm_security::{Capability, CapabilitySet, Grant};
use sixm_telemetry::SystemClock;

const TICKS: usize = 1001;
/// Reads and writes in a tick.
const ACCESSES: u32 = 1_000;
const ACCESS_BUDGET: Duration = Duration::from_micros(1);
const ENTITIES: u32 = 64;
/// A full server of the developer mode, where everyone sees every entity.
const CLIENTS: u32 = 8;
const DIFF_BUDGET: Duration = Duration::from_micros(2);

struct Nobody;
impl Convars for Nobody {}
impl Entities for Nobody {}
impl Kvp for Nobody {}
impl Players for Nobody {}
impl ServerEntities for Nobody {}

/// A host with a thread that does `each` in every tick.
fn host(prepare: &str, each: &str) -> LuaHost {
    let mut host = LuaHost::server(roomy(), Arc::new(SystemClock), Arc::new(Nobody));
    let source = &format!(
        "{prepare}
        local lap = 0
        CreateThread(function()
            while true do
                lap = lap + 1
                {each}
                Wait(0)
            end
        end)"
    );
    let file = "bench.lua";
    let grants = [Capability::StateBagRead, Capability::StateBagWrite].map(Grant::Capability);
    let grants = CapabilitySet::from_iter(grants);
    let started = host.start(&manifest("bench"), grants, &[Script { file, source }]);
    started.expect("resource");
    // `Wait(0)` is over a microsecond later.
    std::thread::sleep(Duration::from_millis(1));
    assert_eq!(host.tick().threads_resumed, 1);
    host
}

/// Half of the accesses read, the others write.
fn read_write() -> LuaHost {
    let each = format!(
        "for _ = 1, {} do state.fuel = lap local fuel = state.fuel end",
        ACCESSES / 2
    );
    host("local state = Entity(4).state", &each)
}

/// One key of each entity changes in every tick.
fn replicated() -> LuaHost {
    let prepare = format!(
        "local states = {{}}
        for id = 1, {ENTITIES} do states[id] = Entity(id).state end"
    );
    let each = "for id, state in states do state.fuel = { value = lap, replicated = true } end";
    let mut host = host(&prepare, each);
    for client in (0..CLIENTS).map(SessionId) {
        host.join(client);
        (1..=ENTITIES).for_each(|id| host.show(client, EntityId::from_bits(id), true));
    }
    host.take_outgoing();
    host
}

/// How many clients are told of how many changes.
fn diff(host: &mut LuaHost) -> usize {
    host.sweep_state(|_| true);
    let sent = host.take_outgoing();
    sent.iter().map(|it| it.to.clients().len()).sum()
}

fn report(name: &str, mut times: Vec<Duration>, count: u32, budget: Duration) {
    times.sort_unstable();
    let took = times[times.len() / 2] / count;
    println!("{name}: {took:?} (budget: <= {budget:?})");
    let is_lenient = std::env::var("SIXM_BENCH_ALLOW_BUDGET_EXCESS").is_ok_and(|it| it == "1");
    if took > budget && !is_lenient {
        eprintln!("{name} is over its budget");
        std::process::exit(1);
    }
}

fn main() {
    if std::env::args().any(|arg| arg == "--bench") {
        let mut host = read_write();
        let ticks = (0..TICKS).map(|_| {
            let started = Instant::now();
            assert_eq!(host.tick().threads_resumed, 1);
            started.elapsed()
        });
        report("state/read_write", ticks.collect(), ACCESSES, ACCESS_BUDGET);

        let mut host = replicated();
        let ticks = (0..TICKS).map(|_| {
            host.tick();
            let started = Instant::now();
            let sent = diff(&mut host);
            let took = started.elapsed();
            assert_eq!(sent, (ENTITIES * CLIENTS) as usize);
            took
        });
        report(
            "state/replicate_diff",
            ticks.collect(),
            ENTITIES,
            DIFF_BUDGET,
        );
    }

    let mut criterion = Criterion::default().configure_from_args();
    let mut host = read_write();
    criterion.bench_function("state/read_write_1000", |b| b.iter(|| host.tick()));
    let mut host = replicated();
    criterion.bench_function("state/tick_64", |b| {
        b.iter(|| {
            host.tick();
            diff(&mut host)
        });
    });
    criterion.final_summary();
}
