//! What the scripts of a client take from a frame: 8 resources that wait, and 8 that would take all
//! there is (scripting.md §4.4 and §6).
//!
//! Run with `cargo bench -p sixm-scripting --bench tick`. An idle tick over its budget exits non-zero
//! unless `SIXM_BENCH_ALLOW_BUDGET_EXCESS=1` is set, which the CI bench job does.

#[path = "../tests/common/mod.rs"]
mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::manifest;
use criterion::Criterion;
use sixm_scripting::api::*;
use sixm_scripting::{Config, LuaHost, Script};
use sixm_security::CapabilitySet;
use sixm_telemetry::SystemClock;

const RESOURCES: usize = 8;
const FRAMES: usize = 1001;
const IDLE_BUDGET: Duration = Duration::from_micros(50);

/// What most scripts do in most frames.
const IDLE: &str = "
    AddEventHandler('nothing', function() end)
    CreateThread(function() while true do Wait(60000) end end)
    CreateThread(function() while true do Wait(60000) end end)
";
/// Some 10 µs in each thread.
const BUSY: &str = "
    for _ = 1, 8 do
        CreateThread(function()
            while true do
                local sum = 0
                for number = 1, 800 do sum += number end
                Wait(0)
            end
        end)
    end
";

struct Nobody;
impl Convars for Nobody {}
impl Entities for Nobody {}
impl Players for Nobody {}
impl Ui for Nobody {}

fn host(source: &str) -> LuaHost {
    let config = Config {
        // The time of a script goes on while a busy machine runs something else. The slice is what is
        // measured here, and it stays as it is.
        cpu_deadline_client: Duration::from_millis(200),
        ..Config::default()
    };
    let mut host = LuaHost::client(config, Arc::new(SystemClock), Arc::new(Nobody));
    for number in 0..RESOURCES {
        let file = "client/main.lua";
        let scripts = [Script { file, source }];
        let manifest = manifest(&format!("resource-{number}"));
        let started = host.start(&manifest, CapabilitySet::default(), &scripts);
        started.expect("resource");
    }
    std::thread::sleep(Duration::from_millis(1));
    // The threads run for the first time.
    for _ in 0..RESOURCES * 8 {
        host.tick();
    }
    host
}

/// The median and the 99th percentile of a tick.
fn times(host: &mut LuaHost) -> (Duration, Duration) {
    let time = |_| {
        let started = Instant::now();
        host.tick();
        started.elapsed()
    };
    let mut times: Vec<_> = (0..FRAMES).map(time).collect();
    times.sort_unstable();
    (times[FRAMES / 2], times[FRAMES * 99 / 100])
}

fn main() {
    let mut idle = host(IDLE);
    if std::env::args().any(|arg| arg == "--bench") {
        assert_eq!(idle.tick().threads_resumed, 0);
        let (took, most) = times(&mut idle);
        println!("tick/idle: {took:?}, p99 {most:?} (budget: <= {IDLE_BUDGET:?})");
        let mut busy = host(BUSY);
        let slice = Config::default().slice_client;
        let resumed = busy.tick().threads_resumed;
        assert!(resumed > 1, "{:?}", busy.take_errors());
        let (busy, most) = times(&mut busy);
        println!("tick/busy: {busy:?}, p99 {most:?} (slice: {slice:?}, and the last thread)");
        let is_lenient = std::env::var("SIXM_BENCH_ALLOW_BUDGET_EXCESS").is_ok_and(|it| it == "1");
        if took > IDLE_BUDGET && !is_lenient {
            eprintln!("tick/idle is over its budget");
            std::process::exit(1);
        }
    }

    let mut criterion = Criterion::default().configure_from_args();
    criterion.bench_function("tick/idle", |b| b.iter(|| idle.tick()));
    criterion.final_summary();
}
