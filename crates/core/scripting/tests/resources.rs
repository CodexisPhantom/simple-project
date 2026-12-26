//! A script asks about resources, reads its files and gives orders, in a host that a lifecycle
//! runs (scripting.md §9).

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use common::{Looks, roomy};
use sixm_resources::config::server_toml::Action;
use sixm_resources::{
    Lifecycle, LifecycleError, Policy, ResourceName, ResourceState as State, Store, TrustPolicy,
    parse_server_toml,
};
use sixm_scripting::api::*;
use sixm_scripting::{Config, LuaHost, Order};
use sixm_security::ResourceMode;
use sixm_telemetry::{Clock, SystemClock};

struct World;
impl Convars for World {}
impl Entities for World {}
impl Kvp for World {}
impl Players for World {}
impl ServerEntities for World {}

/// A server with a store of its own, which goes at the end.
struct Server {
    root: PathBuf,
    resources: Lifecycle<LuaHost>,
}

impl Server {
    fn new(server_toml: &str) -> Self {
        Self::with(server_toml, roomy(), Arc::new(SystemClock))
    }

    fn with(server_toml: &str, config: Config, clock: Arc<dyn Clock>) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("sixm-resources-{}-{number}", std::process::id());
        let file = parse_server_toml(server_toml).expect("a server.toml");
        let policy = Policy {
            mode: ResourceMode::Developer,
            grants: file.grants,
            trust: TrustPolicy::default(),
            limit_caps: file.limit_caps,
        };
        // As the server does.
        let config = Config {
            max_threads_server: file.limit_caps.threads,
            ..config
        };
        let host = LuaHost::server(config, clock, Arc::new(World));
        Self {
            root: std::env::temp_dir().join(name),
            resources: Lifecycle::new(host, policy),
        }
    }

    /// Writes a package: `more` goes into its manifest, which has one script and `shared.lua`.
    fn write(&self, name: &str, more: &str, script: &str) {
        let folder = self.folder(name);
        std::fs::create_dir_all(&folder).expect("a folder");
        let manifest = format!(
            "manifest_version = 1\nname = \"{name}\"\nversion = \"1.0.0\"\n\
             shared_scripts = [\"shared.lua\"]\nserver_scripts = [\"main.lua\"]\n{more}"
        );
        for (file, text) in [
            ("resource.toml", &*manifest),
            ("shared.lua", "SHARED = 1"),
            ("main.lua", script),
        ] {
            std::fs::write(folder.join(file), text).expect("a file");
        }
    }

    fn folder(&self, name: &str) -> PathBuf {
        self.root.join("resources").join(name)
    }

    fn read_store(&mut self) {
        let (store, unusable) = Store::read(&sixm_resources::Config::for_root(&self.root));
        assert!(unusable.is_empty(), "{unusable:?}");
        self.resources.install(store);
    }

    fn ensure(&mut self, name: &str) -> Result<(), LifecycleError> {
        self.read_store();
        self.resources.ensure(&resource(name))
    }

    fn runs(&mut self, name: &str) {
        self.ensure(name).unwrap_or_else(|error| panic!("{error}"));
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn resource(name: &str) -> ResourceName {
    ResourceName::parse(name).expect("a name")
}

#[test]
fn a_script_sees_the_states_of_all_that_is_installed() {
    let mut server = Server::new("");
    server.write("chat", "", "assert(SHARED == 1)");
    server.write("broken", "", "\nerror('oh no')");
    server.write("races", "", "");
    server.write(
        "phone",
        "dependencies = [\"chat@^1\"]",
        "assert(GetCurrentResourceName() == 'phone')
        assert(GetResourceState('phone') == 'starting')
        assert(GetResourceState('nothing') == 'absent')
        local all = ListResources()
        assert(all.chat == 'started' and all.races == 'stopped' and all.broken == 'failed')
        assert(all.phone == 'starting' and #all == 0)",
    );
    let error = server.ensure("broken").unwrap_err().to_string();
    assert!(error.contains("broken/main.lua:2: oh no"), "{error}");
    let State::Failed(why) = server.resources.state(&resource("broken")) else {
        panic!("it failed");
    };
    assert_eq!(why, error);
    server.runs("phone");
}

#[test]
fn a_file_of_the_manifest_is_one_string_and_no_other_file_can_be_read() {
    let mut server = Server::new("");
    server.write(
        "phone",
        "files = [\"map.bin\", \"later.txt\"]",
        "assert(LoadResourceFile('map.bin') == '\\xff\\0A')
        for _, path in { 'main.lua', '../phone/map.bin', 'resource.toml' } do
            local ok, why = pcall(LoadResourceFile, path)
            assert(not ok and string.find(why, 'is not in the `files`', 1, true), why)
        end
        exports = nil
        CreateThread(function() LoadResourceFile('later.txt') end)",
    );
    let folder = server.folder("phone");
    std::fs::write(folder.join("map.bin"), [0xff, 0, 0x41]).expect("a file");
    std::fs::write(folder.join("later.txt"), "a").expect("a file");
    server.runs("phone");

    // What the digest was made of is what a script gets.
    std::fs::write(folder.join("later.txt"), "b").expect("a file");
    std::thread::sleep(Duration::from_millis(1));
    let host = server.resources.backend();
    host.tick();
    let errors = host.take_errors();
    assert!(
        errors[0].message.contains("later.txt changed"),
        "{errors:?}"
    );
}

#[test]
fn an_order_waits_for_the_end_of_the_tick() {
    let mut server = Server::new("");
    server.write("chat", "", "");
    server.write(
        "admin",
        "capabilities = [\"resources.manage\"]",
        "Ensure('chat')
        assert(GetResourceState('chat') == 'stopped')
        Restart('admin')
        local ok, why = pcall(Stop, 'nothing')
        assert(not ok and string.find(why, 'there is no `nothing`', 1, true), why)
        for _ = 1, 62 do Stop('chat') end
        ok, why = pcall(Stop, 'chat')
        assert(not ok and string.find(why, 'rate-limited', 1, true), why)",
    );
    server.runs("admin");
    let orders = server.resources.backend().take_orders();
    assert_eq!(orders.len(), 64);
    let order = |action, name| Order {
        by: resource("admin"),
        action,
        resource: resource(name),
    };
    assert_eq!(orders[0], order(Action::Ensure, "chat"));
    assert_eq!(orders[1], order(Action::Restart, "admin"));
    assert!(server.resources.backend().take_orders().is_empty());

    server.write("nosy", "", "Stop('chat')");
    let error = server.ensure("nosy").unwrap_err().to_string();
    assert!(error.contains("capability-denied"), "{error}");
}

/// A grant and a `revoke` of the same, for a function that needs it.
#[test]
fn server_toml_decides_what_a_script_may_call() {
    let spawns = "local ok, why = pcall(CreatePed, { kind = 'ped', model = 'a',
            at = vector.create(0, 0, 0), heading = 0 })
        assert(string.find(why, 'does not serve', 1, true), why)";
    let declared = "capabilities = [\"game.spawn\"]";
    let start = |server_toml: &str| {
        let mut server = Server::new(server_toml);
        server.write("phone", declared, spawns);
        server.ensure("phone").map_err(|error| error.to_string())
    };
    let grant = "[capabilities.phone]\ngrant = [\"game.spawn\"]\n";
    start(grant).expect("it is granted, and this host has no world");
    let error = start(&format!("{grant}revoke = [\"game.spawn\"]\n")).unwrap_err();
    assert!(error.ends_with(&format!("\n{grant}")), "{error}");

    // One that developer mode gives by itself, and that a line takes away.
    let mut server = Server::new("[capabilities.admin]\nrevoke = [\"resources.manage\"]\n");
    server.write("admin", "capabilities = [\"resources.manage\"]", "");
    assert!(server.ensure("admin").is_err());
}

#[test]
fn a_resource_that_does_not_learn_ends_and_the_lifecycle_knows() {
    // Each look at the clock is 5 µs, so a script that loops is soon over its 200.
    let mut server = Server::with("", Config::default(), Looks::new(0, 5));
    server.write(
        "slow",
        "[limits]\ncpu_ms_per_tick = 0.2",
        "for _ = 1, 6 do
            CreateThread(function() while true do end end)
        end",
    );
    server.runs("slow");
    server.resources.take_changes();
    for _ in 0..40 {
        server.resources.backend().tick();
        server.resources.sweep();
    }
    let changes = server.resources.take_changes();
    assert_eq!(changes.len(), 1, "{changes:?}");
    let text = changes[0].to_string();
    assert!(
        text.starts_with("slow failed: it went over its limits"),
        "{text}"
    );
}

#[test]
fn the_limits_of_a_manifest_count() {
    let threads = "local made = 0
        for _ = 1, 100 do
            if not pcall(CreateThread, function() Wait(1000) end) then break end
            made += 1
        end
        assert(made == EXPECTED, made)";
    let mut server = Server::new("[resources]\nmax_threads = 80\n");
    let script = |expected: &str| threads.replace("EXPECTED", expected);
    // The script itself is one of them.
    server.write("few", "[limits]\nthreads = 4", &script("3"));
    server.write("many", "[limits]\nthreads = 80", &script("79"));
    // One that asks for none has what the operator says.
    server.write("usual", "", &script("79"));
    for name in ["few", "many", "usual"] {
        server.runs(name);
    }
    server.write("greedy", "[limits]\nthreads = 81", "");
    let error = server.ensure("greedy").unwrap_err().to_string();
    assert!(error.contains("max_threads = 81"), "{error}");
}

/// The budget is 5 ms without the time of the scripts, on a release build. This one is not.
#[test]
fn a_resource_with_three_scripts_starts_at_once() {
    let mut server = Server::new("");
    server.write("phone", "", "print('hello')");
    server.read_store();
    let started = Instant::now();
    server
        .resources
        .ensure(&resource("phone"))
        .expect("started");
    let took = started.elapsed();
    assert!(took < Duration::from_millis(250), "{took:?}");
}
