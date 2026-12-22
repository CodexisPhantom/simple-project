//! What it costs to call an export and to read a command (scripting.md §10.2, §10.3 and §6).
//!
//! Run with `cargo bench -p sixm-scripting --bench export`. One over its budget exits non-zero
//! unless `SIXM_BENCH_ALLOW_BUDGET_EXCESS=1` is set, which the CI bench job does.

#[path = "../tests/common/mod.rs"]
mod common;

use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{declaring, manifest, roomy};
use criterion::Criterion;
use sixm_scripting::api::*;
use sixm_scripting::{LuaHost, Script};
use sixm_security::CapabilitySet;
use sixm_telemetry::SystemClock;

const ROUNDS: usize = 1001;
const CALLS: u32 = 64;
const BUDGET: Duration = Duration::from_micros(5);

struct Nobody;
impl Convars for Nobody {}
impl Entities for Nobody {}
impl Events for Nobody {}
impl Kvp for Nobody {}
impl Players for Nobody {}
impl Resources for Nobody {}
impl ServerEntities for Nobody {}
impl StateBags for Nobody {}

const DECLARED: &str = r#"
    [[exports]]
    name = "count"
    side = "server"
    params = { player = "player" }
    returns = "u32"

    [[commands]]
    name = "phone"
    args = { sub = "enum(dial,hangup)", number = "u32" }
"#;

fn median(mut round: impl FnMut()) -> Duration {
    let times = (0..ROUNDS).map(|_| {
        let started = Instant::now();
        round();
        started.elapsed()
    });
    let mut times: Vec<_> = times.collect();
    times.sort_unstable();
    times[ROUNDS / 2] / CALLS
}

fn main() {
    let mut host = LuaHost::server(roomy(), Arc::new(SystemClock), Arc::new(Nobody));
    let source = "exports('count', function(player) return player end)
        RegisterCommand('phone', function() end)";
    let file = "bench.lua";
    let nothing = CapabilitySet::default;
    let contacts = declaring("contacts", DECLARED);
    let started = host.start(&contacts, nothing(), &[Script { file, source }]);
    started.expect("contacts");
    let phone = host.start(&manifest("phone"), nothing(), &[]);
    let vm = host.vm(phone.expect("phone")).expect("it runs");
    let source = format!("for _ = 1, {CALLS} do exports.contacts:count(7) end");
    let calls = vm.lua().load(source).into_function().expect("chunk");
    let mut call = || calls.call::<()>(()).expect("answers");
    // A line and its handler: the queue takes 1,024 of them, so they have to run.
    let mut type_lines = || {
        for _ in 0..CALLS {
            host.run_command(None, black_box("phone dial 112"))
                .expect("a command");
        }
        assert_eq!(host.tick().threads_resumed, CALLS);
    };

    if std::env::args().any(|arg| arg == "--bench") {
        let is_lenient = std::env::var("SIXM_BENCH_ALLOW_BUDGET_EXCESS").is_ok_and(|it| it == "1");
        for (name, took) in [
            ("export/call", median(&mut call)),
            ("command/parse", median(&mut type_lines)),
        ] {
            println!("{name}: {took:?} (budget: <= {BUDGET:?})");
            if took > BUDGET && !is_lenient {
                eprintln!("{name} is over its budget");
                std::process::exit(1);
            }
        }
    }

    let mut criterion = Criterion::default().configure_from_args();
    criterion.bench_function("export/call_64", |b| b.iter(&mut call));
    criterion.bench_function("command/run_64", |b| b.iter(&mut type_lines));
    criterion.final_summary();
}
