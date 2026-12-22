//! What a state costs before any script runs in it, without and with the functions of the host
//! (scripting.md §4.3 and §6).
//!
//! Run with `cargo bench -p sixm-scripting --bench vm`. A state over its budget exits non-zero
//! unless `SIXM_BENCH_ALLOW_BUDGET_EXCESS=1` is set, which the CI bench job does.

#[path = "../tests/common/mod.rs"]
mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::manifest;
use criterion::Criterion;
use sixm_resources::ResourceName;
use sixm_scripting::api::{Convars, Entities, Events, Players, Resources, StateBags, Ui};
use sixm_scripting::{Config, LuaHost, Vm};
use sixm_security::CapabilitySet;
use sixm_security::capability::Side;
use sixm_telemetry::SystemClock;

const RUNS: usize = 101;
const CREATE_BUDGET: Duration = Duration::from_millis(1);
/// On top of the state.
const GLOBALS_BUDGET: Duration = Duration::from_micros(200);

struct Nobody;
impl Convars for Nobody {}
impl Entities for Nobody {}
impl Events for Nobody {}
impl Players for Nobody {}
impl Resources for Nobody {}
impl StateBags for Nobody {}
impl Ui for Nobody {}

fn timed<T>(make: impl FnOnce() -> T) -> (Duration, T) {
    let started = Instant::now();
    let made = make();
    (started.elapsed(), made)
}

fn median(times: impl Iterator<Item = Duration>) -> Duration {
    let mut times: Vec<_> = times.collect();
    times.sort_unstable();
    times[times.len() / 2]
}

fn main() {
    let (name, config) = (
        ResourceName::parse("bench").expect("name"),
        Config::default(),
    );
    let create = || Vm::new(&name, Side::Client, &config, Arc::new(SystemClock)).expect("state");

    let host = || LuaHost::client(config.clone(), Arc::new(SystemClock), Arc::new(Nobody));
    let start = |host: &mut LuaHost| {
        let started = host.start(&manifest("bench"), CapabilitySet::default(), &[]);
        started.expect("resource")
    };

    if std::env::args().any(|arg| arg == "--bench") {
        let mut one = host();
        // They take turns, so that both find the same memory to reuse.
        let times = (0..2 * RUNS).map(|_| {
            let (created, vm) = timed(create);
            drop(vm);
            let (started, id) = timed(|| start(&mut one));
            assert!(one.stop(id));
            (created, started)
        });
        let times: Vec<_> = times.skip(RUNS).collect();
        let created = median(times.iter().map(|it| it.0));
        println!("lua/state_create: {created:?} (budget: <= {CREATE_BUDGET:?})");
        // A state with the functions, less a state without.
        let globals = median(times.iter().map(|it| it.1)).saturating_sub(created);
        println!("lua/globals_install: {globals:?} (budget: <= {GLOBALS_BUDGET:?})");
        let vm = create();
        vm.lua().gc_collect().expect("collection");
        println!("lua/state_idle: {} bytes", vm.used_memory());
        let mut other = host();
        let id = start(&mut other);
        let with_globals = other.vm(id).expect("it runs");
        with_globals.lua().gc_collect().expect("collection");
        let more = with_globals.used_memory() - vm.used_memory();
        println!("lua/globals_idle: {more} bytes more");
        let is_lenient = std::env::var("SIXM_BENCH_ALLOW_BUDGET_EXCESS").is_ok_and(|it| it == "1");
        if (created > CREATE_BUDGET || globals > GLOBALS_BUDGET) && !is_lenient {
            eprintln!("a state is over its budget");
            std::process::exit(1);
        }
    }

    let mut criterion = Criterion::default().configure_from_args();
    criterion.bench_function("lua/state_create", |b| b.iter(create));
    criterion.bench_function("lua/start_empty", |b| {
        let mut host = host();
        b.iter(|| {
            let id = start(&mut host);
            host.stop(id)
        });
    });
    criterion.final_summary();
}
