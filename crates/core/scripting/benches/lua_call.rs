//! What a call from Lua into the host costs, and the worst call that nothing can interrupt
//! (scripting.md §4.4 and §6).
//!
//! Run with `cargo bench -p sixm-scripting --bench lua_call`. A call over its budget exits non-zero
//! unless `SIXM_BENCH_ALLOW_BUDGET_EXCESS=1` is set, which the CI bench job does.

use std::hint::black_box;
#[path = "../tests/common/mod.rs"]
mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::manifest;
use criterion::Criterion;
use sixm_resources::ResourceName;
use sixm_scripting::api::*;
use sixm_scripting::{Config, LuaHost, TickBudget, Vm};
use sixm_security::capability::Side;
use sixm_security::{Capability, CapabilitySet, Grant};
use sixm_telemetry::SystemClock;

const CALLS: u32 = 10_000;
const CALL_BUDGET_NS: f64 = 1_000.0;

fn vm() -> Vm {
    let config = Config {
        max_memory_server: 64 << 20,
        ..Config::default()
    };
    Vm::new(
        &ResourceName::parse("bench").expect("name"),
        Side::Server,
        &config,
        Arc::new(SystemClock),
    )
    .expect("state")
}

/// Moves everything without a word.
struct Game;
impl Entities for Game {
    fn set_coords(&self, _: &Caller, entity: EntityId, at: Vector3) -> HostResult<()> {
        black_box((entity, at));
        Ok(())
    }
}
impl Convars for Game {}
impl Events for Game {}
impl Players for Game {}
impl Resources for Game {}
impl StateBags for Game {}
impl Ui for Game {}

/// The time of one `SetEntityCoords`: the check, two arguments and the call.
fn generated_call() -> f64 {
    let clock = Arc::new(SystemClock);
    let mut host = LuaHost::client(Config::default(), clock, Arc::new(Game));
    let granted = CapabilitySet::from_iter([Grant::Capability(Capability::GameWrite)]);
    let id = host
        .start(&manifest("bench"), granted, &[])
        .expect("resource");
    let source = "local at = vector.create(1, 2, 3)
        for i = 1, ... do SetEntityCoords(i, at) end";
    let vm = host.vm(id).expect("it runs");
    let lua = vm.lua();
    let calls = lua.load(source).into_function().expect("chunk");
    let took = median(51, || calls.call::<()>(CALLS).expect("calls"));
    took.as_nanos() as f64 / f64::from(CALLS)
}

/// The median of a few runs.
fn median(runs: usize, mut run: impl FnMut()) -> Duration {
    let time = |_| {
        let started = Instant::now();
        run();
        started.elapsed()
    };
    let mut times: Vec<_> = (0..runs).map(time).collect();
    times.sort_unstable();
    times[runs / 2]
}

/// The slowest calls that the guards let through and that the interrupt cannot stop, on as much as
/// fits into the state of a client.
fn uninterruptible(vm: &Vm) {
    let chunk = r#"
        local kind = ...
        local text = ("a"):rep(1048576)
        if kind == "find" then
            local wanted = ("a"):rep(255) .. "b"
            return function() return text:find(wanted, 1, true) end
        elseif kind == "load" then
            local source = ("x=1 "):rep(16384)
            return function() return load(source) end
        elseif kind == "rep" then
            return function() return ("a"):rep(1048576) end
        end
        local list = table.create(131072)
        for index = 1, 131072 do list[index] = index * 7919 % 131072 end
        return function() table.sort(table.clone(list)) end
    "#;
    for (kind, size) in [
        ("find", "256 bytes in 1 MiB"),
        ("load", "64 KiB"),
        ("rep", "1 MiB"),
        ("sort", "131072 numbers"),
    ] {
        let make = vm.lua().load(chunk);
        let call: mlua::Function = make.call(kind).expect("function");
        let took = median(5, || call.call::<()>(()).expect("call"));
        println!("lua/uninterruptible, {kind} of {size}: {took:?}");
    }
}

/// How late a script ends that searches as badly as it can.
fn overrun(vm: &Vm) {
    let source = "('a'):rep(1048576):find('.-.-.-b')";
    let slice = Duration::from_millis(1);
    let took = median(51, || {
        let mut tick = TickBudget::new(0, slice);
        vm.run(&mut tick, "bench.lua", source).expect_err("budget");
    });
    println!("lua/stopped_search: {took:?} of 500µs");
}

fn main() {
    let vm = vm();
    let add = |_: &mlua::Lua, (a, b): (i64, i64)| Ok(a + b);
    let add = vm.lua().create_function(add).expect("function");
    vm.lua().globals().set("add", add).expect("global");
    let source = "local add, calls = add, ...\nfor i = 1, calls do add(i, 1) end";
    let calls = vm.lua().load(source).into_function().expect("chunk");

    if std::env::args().any(|arg| arg == "--bench") {
        let took = median(51, || calls.call::<()>(CALLS).expect("calls"));
        let one = took.as_nanos() as f64 / f64::from(CALLS);
        println!("lua/host_call: {one:.0} ns (budget: <= {CALL_BUDGET_NS} ns)");
        let generated = generated_call();
        println!("lua/generated_call: {generated:.0} ns (budget: <= {CALL_BUDGET_NS} ns)");
        uninterruptible(&vm);
        overrun(&vm);
        let is_lenient = std::env::var("SIXM_BENCH_ALLOW_BUDGET_EXCESS").is_ok_and(|it| it == "1");
        if one.max(generated) > CALL_BUDGET_NS && !is_lenient {
            eprintln!("a call into the host is over its budget");
            std::process::exit(1);
        }
    }

    let mut criterion = Criterion::default().configure_from_args();
    criterion.bench_function("lua/host_call", |b| {
        b.iter_custom(|iterations| {
            let started = Instant::now();
            calls.call::<()>(black_box(iterations)).expect("calls");
            started.elapsed()
        });
    });
    criterion.final_summary();
}
