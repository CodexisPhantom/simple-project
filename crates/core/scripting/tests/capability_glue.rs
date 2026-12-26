//! The check in front of every function (scripting.md §5): one denied call per capability, which
//! names it, leaves an audit record, and reaches neither the arguments nor the API.
//!
//! It is here and not in `sixm-security`, which this crate depends on.

mod common;

use std::sync::Arc;

use common::{Lines, manifest, roomy};
use sixm_scripting::api::*;
use sixm_scripting::{Error, ErrorKind, LuaHost, Script};
use sixm_security::{Capability, CapabilitySet, Grant};
use sixm_telemetry::SystemClock;

/// Whoever gets through is told that nobody serves the function.
struct Nobody;
impl Convars for Nobody {}
impl Entities for Nobody {}
impl Kvp for Nobody {}
impl Players for Nobody {}
impl ServerEntities for Nobody {}
impl Ui for Nobody {}

/// A function behind each capability, called without arguments: a denied call is denied before
/// they are missed.
const fn behind(capability: Capability) -> &'static str {
    match capability {
        Capability::ConvarRead => "GetConvar",
        Capability::ConvarWrite => "SetConvar",
        Capability::GameNative => "InvokeNative",
        Capability::GameRead => "GetPlayerPosition",
        Capability::GameSpawn => "CreatePed",
        Capability::GameWrite => "SetEntityCoords",
        Capability::KvpRead => "GetResourceKvp",
        Capability::KvpWrite => "SetResourceKvp",
        Capability::NetTrigger => "TriggerServerEvent",
        Capability::PlayersAdmin => "KickPlayer",
        Capability::PlayersBan => "BanPlayer",
        Capability::PlayersRead => "GetPlayers",
        Capability::ResourcesManage => "Stop",
        Capability::RoutingBucket => "SetPlayerRoutingBucket",
        Capability::StateBagRead => "GetStateBagValue",
        Capability::StateBagWrite => "SetStateBagValue",
        Capability::UiPage => "SendNUIMessage",
    }
}

fn call(capability: Capability, granted: CapabilitySet, source: &str) -> (Error, Vec<String>) {
    let clock = Arc::new(SystemClock);
    let config = sixm_scripting::Config {
        cpu_deadline_client: roomy().cpu_deadline_server,
        slice_client: roomy().cpu_deadline_server,
        ..roomy()
    };
    let mut host = if capability == Capability::UiPage {
        LuaHost::client(config, clock, Arc::new(Nobody))
    } else {
        LuaHost::server(config, clock, Arc::new(Nobody))
    };
    let file = "main.lua";
    let lines = Lines::default();
    let started = tracing::subscriber::with_default(lines.clone(), || {
        host.start(&manifest("races"), granted, &[Script { file, source }])
    });
    // The error itself is in the log too, below the record.
    let mut records = lines.taken();
    records.retain(|line| !line.starts_with("ERROR [races]"));
    (started.expect_err("nobody serves it"), records)
}

#[test]
fn every_capability_is_checked_and_a_denied_call_is_on_record() {
    // The store of the convars asks for `convar.read`, and only for a secret one.
    let checked = |it: &Capability| *it != Capability::ConvarRead;
    for capability in Capability::ALL.into_iter().filter(checked) {
        let source = format!("{}()", behind(capability));
        // Everything but the one it needs.
        let mut granted = CapabilitySet::from_iter(Capability::ALL.map(Grant::Capability));
        granted.revoke(capability);
        let (error, lines) = call(capability, granted, &source);
        let Error::Script(error) = error else {
            panic!("{error}");
        };
        assert_eq!(error.kind, ErrorKind::CapabilityDenied, "{error}");
        let message = format!("capability-denied: `{capability}` is not granted to `races`");
        assert_eq!(error.message, message);
        let record = format!(
            "WARN a call was denied kind=CapabilityDenied resource=\"races\" \
             capability=\"{capability}\" count=1"
        );
        assert_eq!(lines, [record]);

        // With it alone, the same call gets past the check.
        let granted = CapabilitySet::from_iter([Grant::Capability(capability)]);
        let (error, lines) = call(capability, granted, &source);
        assert!(!error.to_string().contains("capability-denied"), "{error}");
        assert_eq!(lines, [""; 0]);
    }
}

#[test]
fn a_loop_of_denied_calls_is_one_record() {
    let source = "for _ = 1, 100 do pcall(GetPlayers) end GetPlayers()";
    let (_, lines) = call(Capability::PlayersRead, CapabilitySet::default(), source);
    assert_eq!(lines.len(), 1, "{lines:?}");
}
