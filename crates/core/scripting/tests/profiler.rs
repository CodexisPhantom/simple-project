//! What the profiler says of resources that run, and what it costs itself (scripting.md §7.5).

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{declaring, manifest, roomy};
use sixm_scripting::api::*;
use sixm_scripting::{LuaHost, ResourceProfile, Script};
use sixm_security::{CapabilitySet, ResourceId};
use sixm_telemetry::{Clock, SystemClock, VirtualClock};

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

struct CountingAllocator;

// SAFETY: every method forwards to the system allocator with unchanged layout
// and pointer arguments.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.with(Cell::get) {
            ALLOCATIONS.with(|count| count.set(count.get() + 1));
        }
        // SAFETY: forwarded unchanged from this allocator method.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: forwarded unchanged from this allocator method.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

struct Nobody;
impl Convars for Nobody {}
impl Entities for Nobody {}
impl Kvp for Nobody {}
impl Players for Nobody {}
impl ServerEntities for Nobody {}

fn host(clock: Arc<dyn Clock>) -> LuaHost {
    LuaHost::server(roomy(), clock, Arc::new(Nobody))
}

fn start(host: &mut LuaHost, name: &str, more: &str, source: &str) -> ResourceId {
    let script = Script {
        file: "server/main.lua",
        source,
    };
    host.start(&declaring(name, more), CapabilitySet::default(), &[script])
        .expect("it starts")
}

fn of(host: &LuaHost, name: &str) -> ResourceProfile {
    let profiles = host.profile();
    let found = profiles.into_iter().find(|it| it.resource == name);
    found.expect("it runs")
}

#[test]
fn a_resource_is_counted_from_its_start_to_its_stop() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut host = host(clock.clone());
    let ring = "[[exports]]\nname = \"ring\"\nside = \"server\"\n";
    start(&mut host, "bank", ring, "exports('ring', function() end)");
    let source = "AddEventHandler('it:rings', function() end)
        SetTimeout(3600000, function() end)
        CreateThread(function()
            while true do
                TriggerEvent('it:rings', {})
                TriggerEvent('nobody:hears', {})
                exports.bank:ring()
                CreateThread(function() error('again') end)
                Wait(100)
            end
        end)";
    let phone = start(&mut host, "phone", "", source);
    for _ in 0..21 {
        clock.advance(100_000);
        host.tick();
    }
    let profile = of(&host, "phone");
    assert_eq!(profile.t, 2_100);
    assert_eq!((profile.events_in, profile.events_out), (10, 20));
    assert_eq!((profile.exports, of(&host, "bank").exports), (0, 21));
    // The one that waits, the one that fails in the next tick, and the timeout.
    assert_eq!(profile.threads, 3);
    assert_eq!((profile.errors, profile.budget_exceeded), (20, 0));
    assert!(profile.memory_bytes > 0 && profile.memory_bytes < profile.memory_cap);
    assert_eq!(host.profile().len(), 2);

    // Another one of the same name begins at zero.
    host.stop(phone);
    assert_eq!(host.profile().len(), 1);
    start(&mut host, "phone", "", "");
    let profile = of(&host, "phone");
    assert_eq!(
        (profile.errors, profile.events_out, profile.threads),
        (0, 0, 0)
    );
}

#[test]
fn the_time_goes_to_whoever_used_it() {
    let mut host = host(Arc::new(SystemClock));
    let work = "[[exports]]\nname = \"work\"\nside = \"server\"\n";
    let busy = "exports('work', function() for _ = 1, 30000 do end end)";
    start(&mut host, "busy", work, busy);
    let calls = "CreateThread(function() while true do exports.busy:work() Wait(0) end end)";
    start(&mut host, "calls", "", calls);
    start(&mut host, "idle", "", "");
    for _ in 0..20 {
        host.tick();
        std::thread::sleep(Duration::from_micros(100));
    }
    let cpu = |name| of(&host, name).cpu_ms_per_tick;
    assert!(cpu("busy") > 2.0 * cpu("calls"), "{:#?}", host.profile());
    assert_eq!(cpu("idle"), 0.0);
}

#[test]
fn a_look_at_sixteen_resources_costs_little_and_allocates_nothing() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut host = host(clock.clone());
    for number in 0..16 {
        host.start(
            &manifest(&format!("resource-{number}")),
            CapabilitySet::default(),
            &[],
        )
        .expect("it starts");
    }
    // The first look makes the rows.
    host.tick();
    COUNTING.with(|it| it.set(true));
    let started = Instant::now();
    for _ in 0..1000 {
        clock.advance(33_333);
        host.tick();
    }
    let took = started.elapsed() / (1000 * 16);
    COUNTING.with(|it| it.set(false));
    assert_eq!(ALLOCATIONS.with(Cell::get), 0);
    assert!(took <= Duration::from_micros(10), "{took:?}");
}
