//! What replicated state costs in a tick in which nobody writes any: no allocation.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;

use common::{manifest, roomy};
use sixm_common::{EntityId, SessionId};
use sixm_scripting::api::*;
use sixm_scripting::{LuaHost, Script};
use sixm_security::{Capability, CapabilitySet, Grant};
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

const ENTITIES: u32 = 64;

#[test]
fn bags_nobody_writes_allocate_nothing() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut host = LuaHost::server(roomy(), clock, Arc::new(Nobody));
    for client in (0..8).map(SessionId) {
        host.join(client);
        (0..ENTITIES).for_each(|id| host.show(client, EntityId::from_bits(id), true));
    }
    let script = Script {
        file: "main.lua",
        source: "for id = 0, 63 do
            local state = Entity(id).state
            for key = 1, 8 do state['key' .. key] = { value = 'text', replicated = true } end
        end",
    };
    let grants = CapabilitySet::from_iter([Grant::Capability(Capability::StateBagWrite)]);
    host.start(&manifest("bank"), grants, &[script])
        .expect("it starts");
    // One message for each key, to all who see the entity.
    let sent = host.take_outgoing();
    assert_eq!(sent.len(), 64 * 8);
    assert!(sent.iter().all(|it| it.to.clients().len() == 8));
    // The first tick makes room for the next ones.
    host.tick();

    COUNTING.set(true);
    let sent = (0..100).map(|_| {
        host.tick();
        host.sweep_state(|_| true);
        host.take_outgoing().len()
    });
    let sent: usize = sent.sum();
    COUNTING.set(false);
    assert_eq!((sent, ALLOCATIONS.get()), (0, 0));
}
