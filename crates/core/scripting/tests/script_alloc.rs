//! What an event and an export call cost in allocations, those of the states included: a payload is
//! not copied for each handler, and names come from the manifest.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;

use common::{declaring, manifest, roomy};
use sixm_common::SessionId;
use sixm_scripting::api::*;
use sixm_scripting::{LuaHost, Received, Script};
use sixm_security::{
    Capability, CapabilitySet, EventId, EventSchema, Grant, Limits, ResourceId, Value,
};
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

const ROUNDS: usize = 100;
const ANN: SessionId = SessionId(7);
const NET: &str = r#"
    [[events]]
    name = "net:ping"
    direction = "client_to_server"
    rate = 64
    fields = { number = "u32", name = "string:1..32" }

    [[events]]
    name = "net:pong"
    direction = "server_to_client"
    rate = 64
    fields = { number = "u32", name = "string:1..32" }
"#;
const EXPORT: &str = r#"
    [[exports]]
    name = "count"
    side = "server"
    params = { player = "player" }
    returns = "u32"
"#;

/// Allocations of one `round`, on average, once everything has grown to its size.
fn allocations(mut round: impl FnMut()) -> usize {
    (0..ROUNDS).for_each(|_| round());
    ALLOCATIONS.set(0);
    COUNTING.set(true);
    (0..ROUNDS).for_each(|_| round());
    COUNTING.set(false);
    ALLOCATIONS.get() / ROUNDS
}

struct Server {
    host: LuaHost,
    clock: Arc<VirtualClock>,
}

impl Server {
    fn new() -> Self {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let host = LuaHost::server(roomy(), clock.clone(), Arc::new(Nobody));
        Self { host, clock }
    }

    fn start(&mut self, name: &str, declared: &str, source: &str) -> ResourceId {
        let grants = CapabilitySet::from_iter([Grant::Capability(Capability::NetTrigger)]);
        let script = Script {
            file: "main.lua",
            source,
        };
        let started = self
            .host
            .start(&declaring(name, declared), grants, &[script]);
        started.expect("it starts")
    }

    /// A tick a while after the last, so that the buckets have room again.
    fn tick(&mut self) {
        self.clock.advance(100_000);
        self.host.tick();
    }
}

fn net_event_with_a_reply() -> usize {
    let mut server = Server::new();
    let source = "RegisterNetEvent('net:ping')
        AddEventHandler('net:ping', function(it, source)
            TriggerClientEvent('net:pong', source, { number = it.number, name = it.name })
        end)";
    let resource = server.start("net", NET, source);
    server.host.join(ANN);
    let ping = declaring("net", NET).events[0].declaration();
    let ping = EventSchema::declare(ping.expect("a declaration"), &Limits::default());
    let ping = ping.expect("a schema");
    let payload = ping.encode(&[("number", Value::Int(7)), ("name", Value::Text("ann"))]);
    let payload = payload.expect("it fits").as_bytes().to_vec();
    let mut sent = Vec::new();
    let count = allocations(|| {
        let received = server.host.receive(ANN, resource, EventId(0), &payload);
        assert_eq!(received, Received::Delivered);
        server.tick();
        sent.append(&mut server.host.take_outgoing());
    });
    // The news that the resource runs, then an answer to each.
    assert_eq!(sent.len(), 1 + 2 * ROUNDS);
    count
}

fn local_event(handlers: usize) -> usize {
    let mut server = Server::new();
    let source = format!(
        "for _ = 1, {handlers} do AddEventHandler('lap', function(it) assert(it.name == 'ann') end) end"
    );
    let resource = server.start("race", "", &source);
    let vm = server.host.vm(resource).expect("it runs");
    let fire = "TriggerEvent('lap', { lap = 3, name = 'ann' })";
    let fire = vm.lua().load(fire).into_function().expect("chunk");
    allocations(|| {
        fire.call::<()>(()).expect("fired");
        server.tick();
    })
}

fn export_call() -> usize {
    let mut server = Server::new();
    let source = "exports('count', function(player) return player end)";
    server.start("contacts", EXPORT, source);
    let phone = server
        .host
        .start(&manifest("phone"), CapabilitySet::default(), &[]);
    let vm = server.host.vm(phone.expect("phone")).expect("it runs");
    let call = "assert(exports.contacts:count(7) == 7)";
    let call = vm.lua().load(call).into_function().expect("chunk");
    allocations(|| call.call::<()>(()).expect("answers"))
}

/// Each bound is what was counted and two more. Before the copies went: 32, 22, 49 and 22.
#[test]
fn events_and_exports_allocate_little() {
    let counted = [
        ("a net event with a reply", net_event_with_a_reply(), 19),
        ("a local event with one handler", local_event(1), 15),
        ("a local event with four handlers", local_event(4), 21),
        ("an export call", export_call(), 15),
    ];
    for (what, count, most) in counted {
        println!("{what}: {count} allocations");
        assert!(count <= most, "{what}: {count} allocations, not {most}");
    }
}
