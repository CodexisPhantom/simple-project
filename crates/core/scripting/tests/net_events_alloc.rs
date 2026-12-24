//! What a flood of net events costs: no allocation, so that refusing is always cheaper than sending.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;

use common::{declaring, roomy};
use sixm_common::SessionId;
use sixm_proto::ControlMessage;
use sixm_scripting::api::*;
use sixm_scripting::{LuaHost, Outgoing, Received, Script, Violation};
use sixm_security::{Capability, CapabilitySet, EventId, Grant};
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

const RING: &str = r#"
    [[events]]
    name = "phone:ring"
    direction = "server_to_client"
    rate = 4
    fields = { from = "string:1..8" }
"#;

/// Starts a script that rings all `clients`, and counts what that takes.
fn ring(clients: u32) -> (usize, Vec<Outgoing>) {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut host = LuaHost::server(roomy(), clock, Arc::new(Nobody));
    (1..=clients).for_each(|client| host.join(SessionId(client)));
    let grants = CapabilitySet::from_iter([Grant::Capability(Capability::NetTrigger)]);
    let script = Script {
        file: "main.lua",
        source: "TriggerClientEvent('phone:ring', nil, { from = 'ann' })",
    };
    ALLOCATIONS.set(0);
    COUNTING.set(true);
    let started = host.start(&declaring("phone", RING), grants, &[script]);
    COUNTING.set(false);
    started.expect("it starts");
    (ALLOCATIONS.get(), host.take_outgoing())
}

#[test]
fn an_event_for_all_is_one_message_and_costs_no_allocation_for_each() {
    let (few, _) = ring(64);
    let (many, sent) = ring(512);
    let ring: Vec<_> = sent
        .iter()
        .filter(|it| matches!(it.message, ControlMessage::NetEvent { .. }))
        .collect();
    assert_eq!(ring.len(), 1);
    // And one that says that the resource runs.
    assert_eq!(sent.len(), 2);
    assert_eq!(ring[0].to.clients().len(), 512);
    // Eight times the clients: a list and a map that grow a few times more.
    assert!(many < few + 100, "{few} allocations for 64, {many} for 512");
}
