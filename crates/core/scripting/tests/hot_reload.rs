//! A resource that starts again when its author saves a file (scripting.md §7.3).

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Lines, listen, roomy};
use sixm_resources::{
    Config, Lifecycle, LimitCaps, Policy, Reload, ResourceName, ResourcePackage, Store,
    TrustPolicy, Watcher,
};
use sixm_scripting::LuaHost;
use sixm_scripting::api::*;
use sixm_security::ResourceMode;
use sixm_telemetry::{MonotonicUs, SystemClock};

struct World;
impl Convars for World {}
impl Entities for World {}
impl Kvp for World {}
impl Players for World {}
impl ServerEntities for World {}

const MANIFEST: &str = "manifest_version = 1\nname = \"phone\"\nversion = \"1.0.0\"\n\
    capabilities = [\"statebag.read\", \"statebag.write\"]\n\
    server_scripts = [\"one.lua\", \"two.lua\", \"three.lua\"]\n";

/// A developer's server with one resource, whose folder goes at the end.
struct Server {
    config: Config,
    resources: Lifecycle<LuaHost>,
    phone: ResourceName,
    lines: Lines,
}

impl Server {
    fn new(tag: &str, last: &str) -> Self {
        listen();
        let name = format!("sixm-hot-{tag}-{}", std::process::id());
        let mut config = Config::for_root(std::env::temp_dir().join(name));
        config.keep_contents = true;
        let policy = Policy {
            mode: ResourceMode::Developer,
            grants: Vec::new(),
            trust: TrustPolicy::default(),
            limit_caps: LimitCaps::default(),
        };
        let host = LuaHost::server(roomy(), Arc::new(SystemClock), Arc::new(World));
        let mut server = Self {
            config,
            resources: Lifecycle::new(host, policy),
            phone: ResourceName::parse("phone").expect("a name"),
            lines: Lines::default(),
        };
        std::fs::create_dir_all(server.folder()).expect("a folder");
        server.save("resource.toml", MANIFEST);
        server.save("one.lua", "version = 'first'");
        server.save("two.lua", "");
        server.save("three.lua", last);
        server.resources.install(server.installed());
        server.resources.start(&server.phone).expect("it starts");
        server
    }

    fn folder(&self) -> PathBuf {
        self.config.store_root.join("phone")
    }

    fn save(&self, file: &str, text: &str) {
        std::fs::write(self.folder().join(file), text).expect("saved");
    }

    fn installed(&self) -> Store {
        Store::read(&self.config).0
    }

    fn reload(&mut self) -> Reload {
        let store = self.installed();
        tracing::subscriber::with_default(self.lines.clone(), || {
            let reloaded = self.resources.reload(&self.phone, store);
            reloaded.expect("it runs")
        })
    }

    fn package(&self) -> &Arc<ResourcePackage> {
        self.resources.package(&self.phone).expect("it runs")
    }

    /// What the scripts print in a tick.
    fn prints(&mut self) -> Vec<String> {
        let lines = self.lines.clone();
        lines.taken();
        tracing::subscriber::with_default(lines.clone(), || {
            for _ in 0..3 {
                self.resources.backend().tick();
            }
        });
        lines.taken()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let root = self.config.store_root.parent().expect("its folder");
        let _ = std::fs::remove_dir_all(root);
    }
}

const SAYS: &str = "CreateThread(function() while true do print(version) Wait(3600000) end end)";
const FIRST: &str = "INFO first resource=phone";
const SECOND: &str = "INFO second resource=phone";

#[test]
fn a_saved_change_runs_within_fifty_milliseconds() {
    let mut server = Server::new("change", SAYS);
    assert_eq!(server.prints(), [FIRST]);
    assert!(matches!(server.reload(), Reload::Unchanged));

    // The fastest of three: a busy machine runs something else in between.
    let mut fastest = Duration::MAX;
    for version in ["third", "fourth", "second"] {
        server.save("one.lua", &format!("version = '{version}'"));
        let store = server.installed();
        let started = Instant::now();
        let reloaded = server.resources.reload(&server.phone, store);
        fastest = fastest.min(started.elapsed());
        assert!(matches!(reloaded, Ok(Reload::Done)), "{reloaded:?}");
    }
    assert!(fastest <= Duration::from_millis(50), "{fastest:?}");
    assert_eq!(server.prints(), [SECOND]);
}

#[test]
fn a_typo_leaves_the_resource_alone() {
    let mut server = Server::new("typo", SAYS);
    let before = server.resources.backend().profile();
    assert_eq!(server.prints(), [FIRST]);

    server.save("three.lua", "local answer =");
    let reloaded = server.reload();
    let Reload::Failed(error) = reloaded else {
        panic!("{reloaded:?}");
    };
    assert!(error.to_string().contains("phone/three.lua:1: "), "{error}");
    let log = server.lines.taken();
    assert_eq!(log.len(), 1, "the error, and no stop: {log:?}");
    assert!(log[0].starts_with("ERROR [phone] error: three.lua:1: "));
    // It never stopped, so its thread does not begin again.
    assert_eq!(server.prints(), [""; 0]);
    let after = server.resources.backend().profile();
    assert_eq!(before[0].errors, after[0].errors);

    // A manifest nobody can read is no package at all.
    server.save("three.lua", SAYS);
    server.save("one.lua", "version = 'second'");
    server.save("resource.toml", "name = 3");
    assert!(matches!(server.reload(), Reload::Unchanged));
    assert_eq!(server.prints(), [""; 0]);

    // Neither may one that asks for what it is not granted.
    let greedy = "[[commands]]\nname = \"kick\"\nrestricted = true\n";
    server.save("resource.toml", &format!("{MANIFEST}{greedy}"));
    assert!(matches!(server.reload(), Reload::Failed(_)));
    assert_eq!(server.prints(), [""; 0]);

    server.save("resource.toml", MANIFEST);
    assert!(matches!(server.reload(), Reload::Done));
    assert_eq!(server.prints(), [SECOND]);
}

#[test]
fn a_script_that_fails_makes_room_for_the_version_before() {
    let mut server = Server::new("back", SAYS);
    let before = server.package().digest;
    server.save("one.lua", "version = 'second'");
    server.save("two.lua", "error('not today')");
    let reloaded = server.reload();
    let Reload::Failed(error) = reloaded else {
        panic!("{reloaded:?}");
    };
    assert!(
        error.to_string().ends_with("two.lua:1: not today"),
        "{error}"
    );
    // The files are the new ones, and what runs is not.
    assert_eq!(server.package().digest, before);
    assert_eq!(server.prints(), [FIRST]);

    server.save("two.lua", "");
    assert!(matches!(server.reload(), Reload::Done));
    assert_eq!(server.prints(), [SECOND]);
}

#[test]
fn state_does_not_outlive_the_version_that_set_it() {
    let source = "print(GlobalState.schema) GlobalState.schema = version";
    let mut server = Server::new("state", source);
    server.lines.taken();
    server.save("one.lua", "version = 'second'");
    assert!(matches!(server.reload(), Reload::Done));
    let lines = server.lines.taken();
    assert!(
        lines.contains(&"INFO nil resource=phone".to_owned()),
        "{lines:?}"
    );
}

#[test]
fn several_files_saved_together_are_one_reload() {
    let mut server = Server::new("once", SAYS);
    let mut watcher = Watcher::default();
    watcher.watch([(server.phone.clone(), server.folder())]);
    let mut reloads = Vec::new();
    // A save of three files, another one 100 ms later, and a third after half a second.
    for ms in (0..1500).step_by(50) {
        match ms {
            0 => {
                server.save("one.lua", "version = 'second'");
                server.save("two.lua", "-- two");
                server.save("three.lua", &format!("{SAYS} -- three"));
            }
            100 => server.save("two.lua", "-- two again"),
            600 => server.save("two.lua", "-- three times"),
            _ => {}
        }
        for name in watcher.look(MonotonicUs(ms * 1000)) {
            assert_eq!(name, server.phone);
            assert!(matches!(server.reload(), Reload::Done), "at {ms} ms");
            reloads.push(ms);
        }
    }
    assert_eq!(reloads, [300, 800]);
}
