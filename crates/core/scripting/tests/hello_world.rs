//! One resource on both sides: it logs, passes a value through the types, and knows its name.

mod common;

use std::sync::Arc;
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
    AddEventHandler("hello:said", function(said)
        print(said.by, said.at)
    end)
    TriggerEvent("hello:said", { by = name, at = vector.create(1, 2, 3) })
    assert(GetGameTimer() >= 0)
"#;

/// The little a hello needs. The rest answers that nobody serves it.
struct World;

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
impl Events for World {}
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

fn greets(mut host: LuaHost, side: Side) {
    let lines = Lines::default();
    let id = tracing::subscriber::with_default(lines.clone(), || {
        let id = start(&mut host, HELLO).expect("the resource starts");
        assert_eq!(host.tick().threads_resumed, 1);
        id
    });
    assert_eq!(host.side(), side);
    let expected = [
        "INFO hello from\thello resource=hello",
        "WARN state: starting resource=hello",
        "INFO hello\tvector(1, 2, 3) resource=hello",
    ];
    assert_eq!(lines.taken(), expected);

    assert!(host.vm(id).is_some());
    assert!(host.stop(id));
    assert!(host.vm(id).is_none() && !host.stop(id));
}

#[test]
fn a_resource_says_hello_on_a_server() {
    let world = Arc::new(World);
    let host = LuaHost::server(config(), Arc::new(SystemClock), world);
    greets(host, Side::Server);
}

#[test]
fn the_same_resource_says_hello_on_a_client() {
    let world = Arc::new(World);
    let host = LuaHost::client(config(), Arc::new(SystemClock), world);
    greets(host, Side::Client);
}

#[test]
fn each_side_has_its_own_functions() {
    let world = Arc::new(World);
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
    let world = Arc::new(World);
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
