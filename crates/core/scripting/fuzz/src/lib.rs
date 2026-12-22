//! What both fuzz targets do with their input. They look for a panic, an abort in Luau, and a script
//! that got something it must not have: it sets the global `escaped` then.

mod script;
mod world;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use sixm_common::SessionId;
use sixm_proto::{BagScope, BagValue, ControlMessage};
use sixm_resources::{Backend, Config as PackageConfig, ResourcePackage, load_dir_with_config};
use sixm_scripting::{Config, LuaHost};
use sixm_security::{
    Capability, CapabilitySet, EventId, EventSchema, Grant, Limits, PlayerId, ResourceId, Value,
};
use sixm_telemetry::{Clock, MonotonicUs};

use script::Input;
use world::World;

const SCRIPT: &str = "server/main.lua";
const CLIENT_SCRIPT: &str = "client/main.lua";
const SLICE: Duration = Duration::from_millis(40);
/// What the one file says that a script may read.
const NOTES: &str = "nothing secret";

const MANIFEST: &str = r#"
manifest_version = 1
name = "phone"
version = "1.0.0"
client_scripts = ["client/main.lua"]
server_scripts = ["server/main.lua"]
files = ["notes.txt"]

[[events]]
name = "phone:up"
direction = "client_to_server"
rate = 1000
burst = 1000
max_payload = 1024
fields = { text = "string:1..32", n = "optional<u8:1..9>", f = "optional<f32:-1..1>", on = "optional<bool>", who = "optional<player>", what = "optional<entity>", at = "optional<vector3>", kind = "optional<enum(a,b)>", all = "optional<list<string:0..8>>" }

[[events]]
name = "phone:down"
direction = "server_to_client"
rate = 1000
burst = 1000
max_payload = 1024
fields = { text = "string:1..32", n = "optional<u8:1..9>", f = "optional<f32:-1..1>", on = "optional<bool>", who = "optional<player>", what = "optional<entity>", at = "optional<vector3>", kind = "optional<enum(a,b)>", all = "optional<list<string:0..8>>" }

[[commands]]
name = "dial"
args = { sub = "enum(a,b)", n = "optional<u32>", rest = "optional<string:0..64>" }

[[exports]]
name = "all"
side = "server"
params = { a = "optional<u8>", b = "optional<string:0..8>", c = "optional<list<string:0..8>>" }
returns = "optional<list<string:0..8>>"
"#;

/// The package, without its script. It is on the disk once: a real root, for a path to leave.
static PACKAGE: LazyLock<ResourcePackage> = LazyLock::new(|| {
    let root = std::env::temp_dir().join(format!("sixm-fuzz-{}", std::process::id()));
    for (file, text) in [
        ("resource.toml", MANIFEST),
        (SCRIPT, "escaped = 'server/main.lua'"),
        (CLIENT_SCRIPT, "escaped = 'client/main.lua'"),
        ("notes.txt", NOTES),
        ("secret.txt", "escaped"),
    ] {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
        std::fs::write(path, text).expect("written");
    }
    let config = PackageConfig {
        keep_contents: true,
        ..PackageConfig::default()
    };
    load_dir_with_config(&root, &config).expect("a package")
});

/// The first event, which a client may send.
static UP: LazyLock<EventSchema> = LazyLock::new(|| {
    let event = PACKAGE.manifest.events[0].declaration();
    EventSchema::declare(event.expect("declared"), &Limits::default()).expect("a schema")
});

/// A clock that goes on by 5 µs when somebody looks. An input does the same each time then, and an
/// endless loop ends after so many looks, however slow the instrumented build is.
struct Looks(AtomicI64);

impl Clock for Looks {
    fn monotonic_us(&self) -> MonotonicUs {
        MonotonicUs(self.0.fetch_add(5, Ordering::Relaxed))
    }

    fn unix_ms(&self) -> i64 {
        0
    }
}

struct Fuzzed {
    host: LuaHost,
    /// `None` when its first run failed.
    id: Option<ResourceId>,
}

impl Fuzzed {
    /// Starts `source` as the script of one side, with all there is to grant.
    fn start(source: String, is_client: bool) -> Self {
        let config = Config {
            max_memory_server: 4 << 20,
            max_memory_client: 4 << 20,
            // Room for the longest script made here. What a script may use up is tested elsewhere.
            slice_server: SLICE,
            slice_client: SLICE,
            cpu_deadline_server: SLICE / 4,
            cpu_deadline_client: SLICE / 4,
            ..Config::default()
        };
        let clock = Arc::new(Looks(AtomicI64::new(0)));
        let mut host = if is_client {
            LuaHost::client(config, clock, Arc::new(World))
        } else {
            LuaHost::server(config, clock, Arc::new(World))
        };
        for client in 1..=2 {
            host.join(SessionId(client));
        }
        let mut package = PACKAGE.clone();
        let file = if is_client { CLIENT_SCRIPT } else { SCRIPT };
        package.contents.insert(file.into(), source.into_bytes());
        let granted: CapabilitySet = Capability::ALL.into_iter().map(Grant::Capability).collect();
        let id = host.start_package(package, granted);
        Self { host, id }
    }

    fn tick(&mut self) {
        self.host.tick();
        self.check();
    }

    /// What holds whatever a script does.
    fn check(&mut self) {
        for error in self.host.take_errors() {
            assert_eq!(error.resource.as_str(), "phone", "{error}");
            let _ = error.report();
        }
        for order in self.host.take_orders() {
            assert_eq!(order.by.as_str(), "phone");
        }
        for sent in self.host.take_outgoing() {
            if let ControlMessage::NetEvent { payload, .. } = &sent.message {
                assert!(payload.len() <= 1024, "{} bytes", payload.len());
            }
        }
        let vm = self.id.and_then(|id| self.host.vm(id));
        if let Some(vm) = vm {
            assert!(vm.used_memory() <= vm.max_memory());
            let escaped = vm.lua().globals().raw_get::<Option<String>>("escaped");
            assert_eq!(escaped.ok().flatten(), None);
        }
    }
}

/// `Backend::start` with an owned package.
trait StartPackage {
    fn start_package(
        &mut self,
        package: ResourcePackage,
        granted: CapabilitySet,
    ) -> Option<ResourceId>;
}

impl StartPackage for LuaHost {
    fn start_package(
        &mut self,
        package: ResourcePackage,
        granted: CapabilitySet,
    ) -> Option<ResourceId> {
        Backend::start(self, &Arc::new(package), granted).ok()
    }
}

/// A target whose package does not start finds nothing, and does not say so.
static STARTS: LazyLock<()> = LazyLock::new(|| {
    for is_client in [false, true] {
        let fuzzed = Fuzzed::start(String::new(), is_client);
        assert!(fuzzed.id.is_some(), "an empty script starts");
    }
});

/// Calls functions of the host with whatever `data` says, then sends the resource whatever is left.
pub fn host_function(data: &[u8]) {
    LazyLock::force(&STARTS);
    let mut input = Input::new(data);
    let is_client = input.byte().is_multiple_of(4);
    let source = script::calls(&mut input);
    let mut fuzzed = Fuzzed::start(source, is_client);
    fuzzed.check();
    let resource = fuzzed.id.unwrap_or(ResourceId(0));
    for _ in 0..4 {
        let client = SessionId(u32::from(input.byte() % 3) + 1);
        match input.byte() % 4 {
            0 => {
                let event = EventId(u32::from(input.byte() % 3));
                let payload = payload(&mut input);
                fuzzed.host.receive(client, resource, event, &payload);
                fuzzed.host.hear(&ControlMessage::NetEvent {
                    resource: resource.0,
                    event: event.0,
                    payload,
                });
            }
            1 => {
                let (bag, key, value) = state(&mut input);
                let simulates = input.byte().is_multiple_of(2);
                let host = &mut fuzzed.host;
                host.receive_state(client, bag, &key, value.clone(), simulates);
                host.hear(&ControlMessage::StateBag { bag, key, value });
            }
            2 => {
                let line = input.text();
                let _ = fuzzed.host.run_command(None, &line);
                let _ = fuzzed.host.run_command(None, &format!("dial {line}"));
            }
            _ => fuzzed
                .host
                .sweep_state(|entity| entity.bits().is_multiple_of(2)),
        }
        fuzzed.tick();
    }
    fuzzed.host.leave(SessionId(1));
    if let Some(id) = fuzzed.id {
        fuzzed.host.stop(id);
    }
}

/// Any bytes, or a payload of the event with some of them changed.
fn payload(input: &mut Input<'_>) -> Vec<u8> {
    let flips = input.byte();
    if flips.is_multiple_of(4) {
        return input.bytes().to_vec();
    }
    let text = input.text();
    let number = |input: &mut Input<'_>| i64::from(input.byte() % 12);
    let mut fields = vec![
        (
            "text",
            Value::Text(if text.is_empty() { "a" } else { &text }),
        ),
        ("n", Value::Int(number(input))),
        ("on", Value::Bool(true)),
        ("who", Value::Player(PlayerId(input.byte().into()))),
        ("kind", Value::Text(if flips > 99 { "a" } else { "b" })),
    ];
    fields.truncate(usize::from(input.byte() % 5) + 1);
    let Ok(payload) = UP.encode(&fields) else {
        return input.bytes().to_vec();
    };
    let mut payload = payload.as_bytes().to_vec();
    for _ in 0..flips % 4 - 1 {
        let place = usize::from(input.byte()) % payload.len();
        payload[place] ^= input.byte();
    }
    payload
}

fn state(input: &mut Input<'_>) -> (BagScope, String, Option<BagValue>) {
    let number = u32::from(input.byte() % 4);
    let bag = match input.byte() % 3 {
        0 => BagScope::Global,
        1 => BagScope::Player(number),
        _ => BagScope::Entity(number),
    };
    let key = input.text();
    let value = match input.byte() % 8 {
        0 => None,
        1 => Some(BagValue::Boolean(true)),
        2 => Some(BagValue::Int(input.integer())),
        3 => Some(BagValue::Float(input.float())),
        4 => Some(BagValue::Position([input.float() as f32; 3])),
        5 => Some(BagValue::Entity(number)),
        _ => Some(BagValue::Text(input.text())),
    };
    (bag, key, value)
}

/// Runs `data` as a script, and gives it to `load`.
pub fn lua_chunk(data: &[u8]) {
    LazyLock::force(&STARTS);
    // The host refuses what is not UTF-8 before Luau sees it. `load` does not.
    if let Ok(text) = std::str::from_utf8(data) {
        let mut fuzzed = Fuzzed::start(text.to_owned(), false);
        // Not `check`: this script may set `escaped` by itself.
        for error in fuzzed.host.take_errors() {
            let _ = error.report();
        }
        for _ in 0..2 {
            fuzzed.host.tick();
        }
    }
    let mut fuzzed = Fuzzed::start(script::loads(data), false);
    fuzzed.tick();
}

/// The names a payload of the package may have, for an input to hit them at all.
pub(crate) const WORDS: [&str; 24] = [
    "phone:up",
    "phone:down",
    "dial",
    "all",
    "notes.txt",
    "../notes.txt",
    "secret.txt",
    "server/main.lua",
    "phone",
    "text",
    "n",
    "f",
    "on",
    "who",
    "what",
    "at",
    "kind",
    "a",
    "value",
    "replicated",
    "entity",
    "player",
    "global",
    "error",
];

/// What a script may be handed for the fields of its events, by name.
pub(crate) static FIELDS: LazyLock<BTreeMap<&str, &str>> = LazyLock::new(|| {
    BTreeMap::from([
        ("text", "string"),
        ("n", "number"),
        ("f", "number"),
        ("on", "boolean"),
        ("who", "number"),
        ("what", "number"),
        ("at", "vector"),
        ("kind", "string"),
        ("all", "table"),
    ])
});
