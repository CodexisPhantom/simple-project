//! One error of each kind, and how it reads (scripting.md §7.4).

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Looks, declaring};
use sixm_scripting::api::*;
use sixm_scripting::{Config, ErrorKind, LuaHost, Script, ScriptError};
use sixm_security::CapabilitySet;
use sixm_telemetry::{Clock, SystemClock};

struct World;
impl Convars for World {}
impl Entities for World {}
impl Kvp for World {}
impl Players for World {}
impl ServerEntities for World {}

const EXPORT: &str =
    "[[exports]]\nname = \"ring\"\nside = \"server\"\nparams = { times = \"u32:1..9\" }\n";

/// The error of `call`, which a function on the second line makes.
fn failing(clock: Arc<dyn Clock>, config: Config, call: &str) -> ScriptError {
    let mut host = LuaHost::server(config, clock, Arc::new(World));
    let source = format!(
        "exports('ring', function() end) local function fails()\n    {call}\n    return 1\nend\n\
         CreateThread(function() local _ = fails() end)"
    );
    let script = Script {
        file: "server/main.lua",
        source: &source,
    };
    let manifest = declaring("phone", EXPORT);
    host.start(&manifest, CapabilitySet::default(), &[script])
        .expect("it starts");
    host.tick();
    host.tick();
    let errors = host.take_errors();
    errors.into_iter().next().expect(call)
}

#[test]
fn each_kind_has_a_prefix_a_place_and_a_trace() {
    let roomy = Config {
        cpu_deadline_server: Duration::from_secs(20),
        slice_server: Duration::from_secs(20),
        ..Config::default()
    };
    let tight = Config {
        check_stride: 1,
        ..Config::default()
    };
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let cases = [
        (ErrorKind::Runtime, "error", "error('no')", "no"),
        (
            ErrorKind::Budget,
            "budget error",
            "while true do end",
            "CPU budget exceeded (500µs per tick)",
        ),
        (
            ErrorKind::MemoryLimit,
            "memory error",
            "local all = {} while true do all[#all + 1] = string.rep('x', 65536) .. #all end",
            "memory limit exceeded (16 MiB)",
        ),
        (
            ErrorKind::Sandbox,
            "sandbox error",
            "load(function() end)",
            "load takes a string only",
        ),
        (
            ErrorKind::CapabilityDenied,
            "capability error",
            "SetResourceKvp('a', 'b')",
            "capability-denied: ",
        ),
        (
            ErrorKind::Schema,
            "schema error",
            "exports.phone:ring('often')",
            "schema-mismatch: times: ",
        ),
    ];
    for (kind, prefix, call, message) in cases {
        let error = if kind == ErrorKind::Budget {
            failing(Looks::new(0, 1), tight.clone(), call)
        } else {
            failing(clock.clone(), roomy.clone(), call)
        };
        assert_eq!(error.kind, kind, "{error:#?}");
        let start = format!("[phone] {prefix}: server/main.lua:2: {message}");
        assert!(error.headline().starts_with(&start), "{error:#?}");
        let trace = "server/main.lua:2  in function 'fails'\n\
            server/main.lua:5  in function 'CreateThread body'\n\
            server/main.lua:5  in main chunk";
        assert_eq!(error.trace, trace, "{kind:?}");
    }
}
