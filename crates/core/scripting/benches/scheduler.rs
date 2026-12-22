//! What it costs to let a thread go on until it waits again (scripting.md §4.5 and §6).
//!
//! Run with `cargo bench -p sixm-scripting --bench scheduler`. A switch over its budget exits
//! non-zero unless `SIXM_BENCH_ALLOW_BUDGET_EXCESS=1` is set, which the CI bench job does.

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
const SWITCH_BUDGET: Duration = Duration::from_micros(2);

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

/// A host with `threads` threads that wait for the next tick, always.
fn host(threads: u32) -> LuaHost {
    let clock = Arc::new(SystemClock);
    let mut host = LuaHost::server(roomy(), clock, Arc::new(Nobody));
    // The file that makes them is one of the 64 a resource may have.
    for (name, count) in [
        ("one", threads.min(63)),
        ("two", threads.saturating_sub(63)),
    ] {
        let source = format!(
            "for _ = 1, {count} do CreateThread(function() while true do Wait(0) end end) end"
        );
        let name = ResourceName::parse(name).expect("name");
        let (file, source) = ("bench.lua", &source);
        let scripts = [Script { file, source }];
        let started = host.start(&name, CapabilitySet::default(), &scripts);
        started.expect("resource");
    }
    // `Wait(0)` is over a microsecond later.
    std::thread::sleep(Duration::from_millis(1));
    assert_eq!(host.tick().threads_resumed, threads);
    host
}

fn main() {
    if std::env::args().any(|arg| arg == "--bench") {
        let mut all = host(64);
        let times = (0..TICKS).map(|_| {
            let started = Instant::now();
            let report = all.tick();
            let took = started.elapsed();
            assert_eq!(report.threads_resumed, 64);
            took
        });
        let mut times: Vec<_> = times.collect();
        times.sort_unstable();
        let took = times[TICKS / 2];
        let one = took / 64;
        println!("scheduler/resume_wait: {one:?} (budget: <= {SWITCH_BUDGET:?})");
        println!(
            "scheduler/resume_64: {took:?} (budget: <= {:?})",
            SWITCH_BUDGET * 64
        );
        let is_lenient = std::env::var("SIXM_BENCH_ALLOW_BUDGET_EXCESS").is_ok_and(|it| it == "1");
        if one > SWITCH_BUDGET && !is_lenient {
            eprintln!("scheduler/resume_wait is over its budget");
            std::process::exit(1);
        }
    }

    let mut criterion = Criterion::default().configure_from_args();
    let mut all = host(64);
    criterion.bench_function("scheduler/resume_64", |b| b.iter(|| all.tick()));
    criterion.final_summary();
}
