//! What a flood of net events costs: no allocation, so that refusing is always cheaper than sending.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;

use common::{declaring, roomy};
use sixm_common::SessionId;
use sixm_scripting::api::*;
use sixm_scripting::{LuaHost, Received, Script, Violation};
use sixm_security::{CapabilitySet, EventId};
use sixm_telemetry::VirtualClock;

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
impl StateBags for Nobody {}

const ANN: SessionId = SessionId(7);
const DIAL: &str = r#"
    [[events]]
    name = "phone:dial"
    direction = "client_to_server"
    rate = 4
    fields = { number = "u32:1..999" }
"#;

#[test]
fn a_refused_event_allocates_nothing() {
    for (violation, payload) in [
        (Violation::Rate, &[][..]),
        (Violation::Schema, &[0xFF; 9][..]),
    ] {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let mut host = LuaHost::server(roomy(), clock.clone(), Arc::new(Nobody));
        let script = Script {
            file: "main.lua",
            source: "RegisterNetEvent('phone:dial')",
        };
        let started = host.start(
            &declaring("phone", DIAL),
            CapabilitySet::default(),
            &[script],
        );
        let phone = started.expect("it starts");
        host.join(ANN);
        if violation == Violation::Rate {
            // Without a payload it is refused too, until the bucket is empty.
            for _ in 0..8 {
                host.receive(ANN, phone, EventId(0), payload);
            }
        }
        let mut receive = || host.receive(ANN, phone, EventId(0), payload);
        // The buckets and the log have seen the client once.
        assert_eq!(receive(), Received::Refused(violation));
        ALLOCATIONS.set(0);
        COUNTING.set(true);
        let refused = [(); 6].map(|()| receive());
        COUNTING.set(false);
        assert_eq!(refused, [Received::Refused(violation); 6]);
        assert_eq!(ALLOCATIONS.get(), 0, "{violation:?}");
    }
}
