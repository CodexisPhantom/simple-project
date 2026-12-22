//! What every host of scripts has to do, tried on each of them: [`lua`] is the one that ships, and
//! [`record`] one without Lua, whose resources are Rust (scripting.md §11).
//!
//! `cargo test -p sixm-scripting --test backends record::` runs the second one alone.

#[path = "../common/mod.rs"]
mod common;
mod lua;
mod record;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use sixm_resources::{
    Config, Lifecycle, LimitCaps, Policy, ResourceName, ResourceState, Store, TrustPolicy,
};
use sixm_scripting::ScriptBackend;
use sixm_scripting::api::{ErrorKind, Payload, PlayerId, Scalar};
use sixm_security::admission::AdmissionMode;
use sixm_security::{Capability, CapabilitySet, Grant, ResourceId};

/// What the resources did, in order. Those of every host write the same lines.
#[derive(Clone, Default)]
pub struct Journal(Arc<Mutex<Vec<String>>>);

impl Journal {
    pub fn write(&self, line: impl Into<String>) {
        self.0.lock().expect("a journal").push(line.into());
    }

    fn taken(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().expect("a journal"))
    }
}

const PHONE: &str = r#"
dependencies = ["chat@^1"]

[[commands]]
name = "dial"
args = { number = "string:1..8" }

[[exports]]
name = "add"
side = "server"
params = { a = "u8", b = "u8" }
returns = "u16"

[[exports]]
name = "fail"
side = "server"
"#;

/// The resources: the name, more of the manifest, and the script for [`lua`]. [`record`] has its
/// own for each.
const RESOURCES: [(&str, &str, &str); 3] = [
    ("chat", "", lua::CHAT),
    ("phone", PHONE, lua::PHONE),
    ("broken", "dependencies = [\"chat@^1\"]", lua::BROKEN),
];

/// The packages on the disk, which go at the end.
struct Packages(PathBuf);

impl Packages {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = format!("sixm-backends-{}-{number}", std::process::id());
        let root = std::env::temp_dir().join(root);
        for (name, more, script) in RESOURCES {
            let folder = root.join("resources").join(name);
            std::fs::create_dir_all(&folder).expect("a folder");
            let manifest = format!(
                "manifest_version = 1\nname = \"{name}\"\nversion = \"1.0.0\"\n\
                 server_scripts = [\"main.lua\"]\ncapabilities = [\"convar.read\"]\n{more}"
            );
            std::fs::write(folder.join("resource.toml"), manifest).expect("a manifest");
            std::fs::write(folder.join("main.lua"), script).expect("a script");
        }
        Self(root)
    }

    fn store(&self) -> Store {
        let (store, unusable) = Store::read(&Config::for_root(&self.0));
        assert!(unusable.is_empty(), "{unusable:?}");
        store
    }
}

impl Drop for Packages {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn name(name: &str) -> ResourceName {
    ResourceName::parse(name).expect("a name")
}

/// `phone` in a host of its own.
fn phone(host: &mut impl ScriptBackend) -> ResourceId {
    let packages = Packages::new();
    let store = packages.store();
    let phone = store.versions(&name("phone")).next().expect("it is there");
    let granted = CapabilitySet::from_iter([Grant::Capability(Capability::ConvarRead)]);
    let started = host.start(&phone.package, granted);
    started.expect("it starts")
}

fn payload(fields: &[(&str, i64)]) -> Payload {
    let fields = fields.iter();
    Payload {
        fields: fields
            .map(|(name, value)| ((*name).to_owned(), Scalar::Int(*value)))
            .collect(),
    }
}

/// Starts, stops and restarts what depends on each other, and takes back a start that fails.
fn lifecycle<B: ScriptBackend>(new: fn(&Journal) -> B) {
    let (journal, packages) = (Journal::default(), Packages::new());
    let policy = Policy {
        mode: AdmissionMode::Developer,
        grants: Vec::new(),
        trust: TrustPolicy::default(),
        limit_caps: LimitCaps::default(),
    };
    let mut resources = Lifecycle::new(new(&journal), policy);
    resources.install(packages.store());

    resources.ensure(&name("broken")).expect_err("it fails");
    assert_eq!(journal.taken(), ["chat starts", "broken starts"]);
    assert_eq!(resources.state(&name("chat")), ResourceState::Stopped);
    assert!(resources.backend().snapshot().is_empty());

    resources.ensure(&name("phone")).expect("it starts");
    assert_eq!(journal.taken(), ["chat starts", "phone starts"]);
    resources.restart(&name("chat")).expect("both restart");
    assert_eq!(journal.taken(), ["chat starts", "phone starts"]);
    let running = resources.backend().snapshot();
    let running: Vec<_> = running.iter().map(|it| it.resource.as_str()).collect();
    assert_eq!(running, ["chat", "phone"]);

    resources.stop_all();
    assert!(resources.backend().snapshot().is_empty());
    assert_eq!(resources.state(&name("phone")), ResourceState::Stopped);
}

/// An event waits for the next tick, and reaches the handlers after one that fails.
fn events(mut host: impl ScriptBackend, journal: &Journal) {
    let phone = phone(&mut host);
    host.tick();
    journal.taken();

    let ring = payload(&[("number", 112)]);
    let mut fire = |event, source| host.dispatch_event(phone, event, &ring, source);
    fire("phone:ring", None).expect("it is fired");
    fire("phone:ring", Some(PlayerId(3))).expect("it is fired");
    fire("phone:nothing", None).expect("nobody has to listen");
    assert_eq!(journal.taken(), [""; 0]);
    let report = host.tick();
    assert_eq!((report.threads_resumed, report.threads_killed), (4, 2));
    let expected = [
        "the first fails",
        "112 rings for nobody",
        "the first fails",
        "112 rings for 3",
    ];
    assert_eq!(journal.taken(), expected);
    assert_eq!(host.snapshot()[0].errors, 2);

    host.stop(phone);
    let fired = host.dispatch_event(phone, "phone:ring", &ring, None);
    assert_eq!(fired.expect_err("it is gone").kind, ErrorKind::NotStarted);
}

/// An export answers at once, and says how it did not.
fn exports(mut host: impl ScriptBackend, journal: &Journal) {
    let phone = phone(&mut host);
    journal.taken();
    let mut call = |name, args| host.call_export(phone, name, args);

    let sum = call("add", payload(&[("a", 40), ("b", 2)]));
    assert_eq!(sum, Ok(payload(&[("result", 42)])));
    let sum = call("add", payload(&[("1", 1), ("2", 2)]));
    assert_eq!(sum, Ok(payload(&[("result", 3)])));
    assert_eq!(journal.taken(), ["adds 40 and 2", "adds 1 and 2"]);

    let mut kind = |name, args| call(name, args).expect_err("it fails").kind;
    let nothing = || payload(&[]);
    assert_eq!(kind("fail", nothing()), ErrorKind::ExportFailed);
    assert_eq!(kind("subtract", nothing()), ErrorKind::NotFound);
    assert_eq!(kind("add", nothing()), ErrorKind::SchemaMismatch);
    assert_eq!(journal.taken(), ["fails"]);
    let cost = &host.snapshot()[0];
    assert_eq!((cost.exports, cost.errors), (2, 1));

    host.stop(phone);
    let answer = host.call_export(phone, "add", nothing());
    assert_eq!(answer.expect_err("it is gone").kind, ErrorKind::NotStarted);
}

/// A command waits for the next tick, like an event.
fn commands(mut host: impl ScriptBackend, journal: &Journal) {
    let phone = phone(&mut host);
    host.tick();
    journal.taken();

    host.run_command(None, "dial 112").expect("there is one");
    let ran = host.run_command(Some(PlayerId(3)), "dial 113");
    ran.expect("anyone may");
    assert_eq!(journal.taken(), [""; 0]);
    host.tick();
    let expected = ["nobody dials 112", "3 dials 113"];
    assert_eq!(journal.taken(), expected);

    let mut kind = |line| host.run_command(None, line).expect_err("it fails").kind;
    assert_eq!(kind("dail 112"), ErrorKind::NotFound);
    assert_eq!(kind("dial"), ErrorKind::InvalidArgument);
    host.stop(phone);
    let ran = host.run_command(None, "dial 112");
    assert_eq!(ran.expect_err("it is gone").kind, ErrorKind::NotFound);
}

/// A function the resource left with the host runs once, in the tick it is due in.
fn callbacks(mut host: impl ScriptBackend, journal: &Journal) {
    phone(&mut host);
    assert_eq!(journal.taken(), ["phone starts"]);
    host.tick();
    assert_eq!(journal.taken(), ["it is time"]);
    host.tick();
    assert_eq!(journal.taken(), [""; 0]);
}

macro_rules! suite {
    ($($scenario:ident)*) => {
        #[test]
        fn lifecycle() {
            crate::lifecycle(new);
        }
        $(#[test]
        fn $scenario() {
            let journal = crate::Journal::default();
            crate::$scenario(new(&journal), &journal);
        })*
    };
}
pub(crate) use suite;

#[test]
fn a_host_can_be_a_trait_object() {
    let journal = Journal::default();
    let hosts: [Box<dyn ScriptBackend>; 2] = [
        Box::new(lua::new(&journal)),
        Box::new(record::new(&journal)),
    ];
    for host in &hosts {
        assert!(host.snapshot().is_empty());
    }
}
