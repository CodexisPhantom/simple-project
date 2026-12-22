//! What a state costs before any script runs in it (scripting.md §4.3 and §6).
//!
//! Run with `cargo bench -p sixm-scripting --bench vm`. A state over its budget exits non-zero
//! unless `SIXM_BENCH_ALLOW_BUDGET_EXCESS=1` is set, which the CI bench job does.

use std::sync::Arc;
use std::time::{Duration, Instant};

use criterion::Criterion;
use sixm_resources::ResourceName;
use sixm_scripting::{Config, Vm};
use sixm_security::capability::Side;
use sixm_telemetry::SystemClock;

const RUNS: usize = 101;
const CREATE_BUDGET: Duration = Duration::from_millis(1);

fn main() {
    let (name, config) = (
        ResourceName::parse("bench").expect("name"),
        Config::default(),
    );
    let create = || Vm::new(&name, Side::Client, &config, Arc::new(SystemClock)).expect("state");

    if std::env::args().any(|arg| arg == "--bench") {
        let time = |_| {
            let started = Instant::now();
            let vm = create();
            let took = started.elapsed();
            drop(vm);
            took
        };
        let mut times: Vec<_> = (0..RUNS).map(time).collect();
        times.sort_unstable();
        let took = times[RUNS / 2];
        println!("lua/state_create: {took:?} (budget: <= {CREATE_BUDGET:?})");
        let vm = create();
        vm.lua().gc_collect().expect("collection");
        println!("lua/state_idle: {} bytes", vm.used_memory());
        let is_lenient = std::env::var("SIXM_BENCH_ALLOW_BUDGET_EXCESS").is_ok_and(|it| it == "1");
        if took > CREATE_BUDGET && !is_lenient {
            eprintln!("lua/state_create is over its budget");
            std::process::exit(1);
        }
    }

    let mut criterion = Criterion::default().configure_from_args();
    criterion.bench_function("lua/state_create", |b| b.iter(create));
    criterion.final_summary();
}
