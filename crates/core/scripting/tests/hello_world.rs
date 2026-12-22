//! One resource on both sides: it logs, passes a value through the types, and knows its name.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::Lines;
use sixm_resources::ResourceName;
use sixm_scripting::api::*;
use sixm_scripting::{Config, Error, ErrorKind, LuaHost, Script};
use sixm_security::capability::Side;
use sixm_security::{CapabilitySet, ResourceId};
use sixm_telemetry::SystemClock;

const HELLO: &str = r#"
    local name = GetCurrentResourceName()
    print("hello from", name)
    write("warn", "state: " .. GetResourceState(name))
    TriggerEvent("hello:said", { by = name, at = vector.create(1, 2, 3) })
    assert(GetGameTimer() >= 0)
"#;

/// The little a hello needs. The rest answers that nobody serves it.
#[derive(Default)]
struct World {
    events: Mutex<Vec<(String, Payload)>>,
}

impl Resources for World {
    fn get_current_name(&self, caller: &Caller) -> HostResult<String> {
        Ok(caller.resource().to_string())
    }
    fn get_state(&self, caller: &Caller, name: &str) -> HostResult<ResourceState> {
        let is_caller = caller.resource().as_str() == name;
        Ok(if is_caller {
            ResourceState::Starting
        } else {
            ResourceState::Absent
        })
    }
}
impl Events for World {
    fn trigger_local(&self, _: &Caller, event: &str, payload: Payload) -> HostResult<()> {
        let mut events = self.events.lock().expect("events");
        events.push((event.to_owned(), payload));
        Ok(())
    }
}
impl Commands for World {}
impl Convars for World {}
impl Entities for World {}
impl Exports for World {}
impl Kvp for World {}
impl Players for World {}
impl ServerEntities for World {}
impl StateBags for World {}
impl Ui for World {}

/// Long enough for a debug build.
fn config() -> Config {
    Config {
        cpu_deadline_server: Duration::from_secs(20),
        cpu_deadline_client: Duration::from_secs(20),
        slice_server: Duration::from_secs(20),
        slice_client: Duration::from_secs(20),
        ..Config::default()
    }
}

fn hello() -> ResourceName {
    ResourceName::parse("hello").expect("name")
}

fn start(host: &mut LuaHost, source: &str) -> Result<ResourceId, Error> {
    let file = "shared/hello.lua";
    host.start(
        &hello(),
        CapabilitySet::default(),
        &[Script { file, source }],
    )
}

fn greets(mut host: LuaHost, world: &World, side: Side) {
    let lines = Lines::default();
    let id = tracing::subscriber::with_default(lines.clone(), || start(&mut host, HELLO));
    let id = id.expect("the resource starts");
    assert_eq!(host.side(), side);
    let expected = [
        "INFO hello from\thello resource=hello",
        "WARN state: starting resource=hello",
    ];
    assert_eq!(lines.taken(), expected);
    let (x, y, z) = (1.0, 2.0, 3.0);
    let fields = vec![
        ("at".to_owned(), Scalar::Position(Vector3 { x, y, z })),
        ("by".to_owned(), Scalar::Text("hello".to_owned())),
    ];
    let events = std::mem::take(&mut *world.events.lock().expect("events"));
    assert_eq!(events, [("hello:said".to_owned(), Payload { fields })]);

    assert!(host.vm(id).is_some());
    assert!(host.stop(id));
    assert!(host.vm(id).is_none() && !host.stop(id));
}

#[test]
fn a_resource_says_hello_on_a_server() {
    let world = Arc::new(World::default());
    let host = LuaHost::server(config(), Arc::new(SystemClock), world.clone());
    greets(host, &world, Side::Server);
}

#[test]
fn the_same_resource_says_hello_on_a_client() {
    let world = Arc::new(World::default());
    let host = LuaHost::client(config(), Arc::new(SystemClock), world.clone());
    greets(host, &world, Side::Client);
}

#[test]
fn each_side_has_its_own_functions() {
    let world = Arc::new(World::default());
    let both = "assert(GetPlayers and TriggerServerEvent and Entity.state.get and CreatePed)";
    let on_server = "assert(GetResourceKvp and not SendNUIMessage)";
    let on_client = "assert(SendNUIMessage and not GetResourceKvp)";
    let mut server = LuaHost::server(config(), Arc::new(SystemClock), world.clone());
    let mut client = LuaHost::client(config(), Arc::new(SystemClock), world);
    for source in [both, on_server] {
        start(&mut server, source).expect(source);
    }
    for source in [both, on_client] {
        start(&mut client, source).expect(source);
    }
}

#[test]
fn a_script_that_fails_leaves_nothing() {
    let world = Arc::new(World::default());
    let mut host = LuaHost::server(config(), Arc::new(SystemClock), world);
    let error = start(&mut host, "\nGetPlayers()").expect_err("it was not granted");
    let Error::Script(error) = error else {
        panic!("{error}");
    };
    assert_eq!(error.kind, ErrorKind::CapabilityDenied);
    assert_eq!((&*error.file, error.line), ("shared/hello.lua", 2));
    let message = "capability-denied: `players.read` is not granted to `hello`";
    assert_eq!(error.message, message);
    assert!(host.vm(ResourceId(1)).is_none());
}
