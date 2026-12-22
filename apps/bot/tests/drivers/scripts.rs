//! The scripts of the test server: the resource `echo`, for the scenario `events`.

use std::sync::Arc;
use std::time::Duration;

use sixm_resources::Manifest;
use sixm_scripting::api::*;
use sixm_scripting::{Config, LuaHost, Script};
use sixm_security::{Capability, CapabilitySet, Grant};
use sixm_telemetry::SystemClock;

/// `echo` needs events only, which the host serves itself.
struct Nobody;

impl Convars for Nobody {}
impl Entities for Nobody {}
impl Kvp for Nobody {}
impl Players for Nobody {}
impl ServerEntities for Nobody {}
impl StateBags for Nobody {}
impl Ui for Nobody {}

/// A host that runs `echo`.
pub fn echo() -> LuaHost {
    // A debug build on a busy machine is slow, and nothing here is about time.
    let roomy = Duration::from_secs(20);
    let config = Config {
        cpu_deadline_server: roomy,
        slice_server: roomy,
        ..Config::default()
    };
    let mut host = LuaHost::server(config, Arc::new(SystemClock), Arc::new(Nobody));
    let manifest = Manifest::parse(include_str!("../echo/resource.toml")).expect("a manifest");
    let grants = CapabilitySet::from_iter([Grant::Capability(Capability::NetTrigger)]);
    let script = Script {
        file: "main.lua",
        source: include_str!("../echo/main.lua"),
    };
    host.start(&manifest, grants, &[script])
        .expect("echo starts");
    host
}
