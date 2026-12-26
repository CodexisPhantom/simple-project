use std::sync::Arc;

use sixm_security::ResourceId;
use sixm_security::ResourceMode;
use sixm_security::capability::{Capability, CapabilitySet};

use super::{Backend, Lifecycle, LifecycleError, Policy, ResourceState};
use crate::config::server_toml::{Action, parse_server_toml};
use crate::manifest::ResourceName;
use crate::package::ResourcePackage;
use crate::store::tests::{name, store};
use crate::trust::TrustPolicy;

/// Notes what it is told. A resource whose author is `broken` has a mistake in its scripts.
#[derive(Default)]
struct Scripts {
    last: u32,
    alive: Vec<(ResourceId, String)>,
    notes: Vec<String>,
    given: Vec<CapabilitySet>,
    ended: Vec<(ResourceId, String)>,
}

impl Backend for Scripts {
    fn check(&mut self, package: &ResourcePackage) -> Result<(), String> {
        match package.manifest.author.as_str() {
            "typo" => Err("server/main.lua:1: what?".to_owned()),
            _ => Ok(()),
        }
    }

    fn start(
        &mut self,
        package: &Arc<ResourcePackage>,
        capabilities: CapabilitySet,
    ) -> Result<ResourceId, String> {
        let manifest = &package.manifest;
        if manifest.author == "broken" {
            return Err(format!("{}/server/main.lua:12: oh no", manifest.name));
        }
        self.last += 1;
        let id = ResourceId(self.last);
        self.alive.push((id, manifest.name.to_string()));
        self.given.push(capabilities);
        Ok(id)
    }

    fn stop(&mut self, id: ResourceId) {
        self.alive.retain(|(alive, _)| *alive != id);
    }

    fn take_ended(&mut self) -> Vec<(ResourceId, String)> {
        std::mem::take(&mut self.ended)
    }

    fn note(&mut self, name: &ResourceName, state: &ResourceState) {
        self.notes.push(format!("{name} {state:?}"));
    }
}

fn policy(server_toml: &str, mode: ResourceMode) -> Policy {
    let config = parse_server_toml(server_toml).expect("a server.toml");
    Policy {
        mode,
        grants: config.grants,
        trust: TrustPolicy::default(),
        limit_caps: config.limit_caps,
    }
}

fn server(server_toml: &str, packages: &[&str]) -> Lifecycle<Scripts> {
    let policy = policy(server_toml, ResourceMode::Developer);
    let mut lifecycle = Lifecycle::new(Scripts::default(), policy);
    lifecycle.install(store(packages));
    lifecycle.backend().notes.clear();
    lifecycle
}

impl Lifecycle<Scripts> {
    fn alive(&self) -> Vec<&str> {
        let alive = self.backend.alive.iter();
        alive.map(|(_, name)| name.as_str()).collect()
    }

    fn changed(&mut self) -> Vec<String> {
        let changes = self.take_changes().into_iter();
        let texts = changes.map(|change| change.to_string());
        let first = |text: String| text.split(',').next().unwrap_or_default().to_owned();
        texts.map(first).collect()
    }

    /// Lets a resource end by itself.
    fn ends(&mut self, resource: &str, why: &str) {
        let alive = &mut self.backend.alive;
        let index = alive.iter().position(|(_, name)| name == resource);
        let (id, _) = alive.remove(index.expect("it runs"));
        self.backend.ended.push((id, why.to_owned()));
        self.sweep();
    }
}

const PHONE: [&str; 3] = [
    "phone 1.0.0: contacts@^1",
    "contacts 1.4.0: db@^2",
    "db 2.1.3",
];
const BROKEN: &str = "| author = \"broken\"";

#[test]
fn a_start_goes_through_all_states_and_is_reported_with_the_digest() {
    let mut server = server("", &["phone 1.0.0"]);
    let phone = name("phone");
    assert_eq!(server.state(&phone), ResourceState::Stopped);
    assert_eq!(server.state(&name("sms")), ResourceState::Absent);

    server.ensure(&phone).expect("started");
    let changes = server.take_changes();
    assert_eq!(
        changes[0].to_string(),
        "phone 1.0.0 started, sha256:abababababab, not signed: only developer mode starts it"
    );
    server.ensure(&phone).expect("it runs");
    assert!(server.take_changes().is_empty(), "nothing to do");
    server.stop(&phone, false).expect("stopped");
    let expected = [
        "phone Starting",
        "phone Started",
        "phone Stopping",
        "phone Stopped",
    ];
    assert_eq!(server.backend().notes, expected);
}

#[test]
fn a_failed_start_leaves_nothing_and_says_why() {
    let broken = format!("{}{BROKEN}", PHONE[1]);
    let mut server = server("", &[PHONE[0], &broken, PHONE[2]]);
    let error = server.ensure(&name("phone")).unwrap_err();
    let why = "contacts/server/main.lua:12: oh no";
    let expected = format!("`phone` needs `contacts`, which failed: {why}");
    assert_eq!(error.to_string(), expected);

    assert!(server.alive().is_empty());
    assert_eq!(server.state(&name("db")), ResourceState::Stopped);
    let failed = |why: &str| ResourceState::Failed(why.to_owned());
    assert_eq!(server.state(&name("contacts")), failed(why));
    assert_eq!(server.state(&name("phone")), failed(&expected));
    assert_eq!(server.changed(), ["db 2.1.3 started", "db stopped"]);
}

#[test]
fn a_failed_start_keeps_what_ran_before() {
    let broken = format!("{}{BROKEN}", PHONE[0]);
    let mut server = server("", &[&broken, PHONE[1], PHONE[2]]);
    server.ensure(&name("db")).expect("started");
    server.ensure(&name("phone")).unwrap_err();
    assert_eq!(server.alive(), ["db"]);
    assert_eq!(server.state(&name("db")), ResourceState::Started);
}

#[test]
fn what_others_need_stops_only_with_force_and_after_them() {
    let mut server = server("", &PHONE);
    server.ensure(&name("phone")).expect("started");
    assert_eq!(server.alive(), ["db", "contacts", "phone"]);
    let error = server.stop(&name("db"), false).unwrap_err();
    assert_eq!(
        error.to_string(),
        "`db` is needed by `phone`, `contacts`; `stop db --force` stops them too"
    );
    assert_eq!(server.alive().len(), 3);
    server.changed();
    server.stop(&name("db"), true).expect("stopped");
    assert_eq!(
        server.changed(),
        ["phone stopped", "contacts stopped", "db stopped"]
    );

    let error = server.stop(&name("db"), true).unwrap_err();
    assert!(matches!(error, LifecycleError::NotRunning(_)), "{error}");
}

#[test]
fn a_restart_takes_the_new_package_and_brings_back_what_needs_it() {
    let mut server = server("", &PHONE);
    server.ensure(&name("phone")).expect("started");
    server.changed();
    let before = server.backend().last;
    server.install(store(&[PHONE[0], PHONE[1], "db 2.2.0"]));
    assert_eq!(server.alive().len(), 3, "nothing happens by itself");
    server.act(Action::Restart, &name("db")).expect("restarted");
    let expected = [
        "phone stopped",
        "contacts stopped",
        "db stopped",
        "db 2.2.0 started",
        "contacts 1.4.0 started",
        "phone 1.0.0 started",
    ];
    assert_eq!(server.changed(), expected);
    // Whoever still has the old id has nothing.
    let alive = &server.backend().alive;
    assert!(alive.iter().all(|(id, _)| id.0 > before), "{alive:?}");
    assert!(server.act(Action::Restart, &name("sms")).is_err());
}

#[test]
fn when_a_restart_fails_what_needs_it_stays_down() {
    let mut server = server("", &PHONE);
    server.ensure(&name("phone")).expect("started");
    server.install(store(&[
        PHONE[0],
        PHONE[1],
        &format!("{}{BROKEN}", PHONE[2]),
    ]));
    let error = server.start(&name("db")).unwrap_err();
    assert_eq!(error.to_string(), "db/server/main.lua:12: oh no");
    assert!(server.alive().is_empty());
    for (resource, needs) in [("contacts", "db"), ("phone", "contacts")] {
        let ResourceState::Failed(why) = server.state(&name(resource)) else {
            panic!("{resource}");
        };
        let expected = format!("`{resource}` needs `{needs}`, which failed: ");
        assert!(why.starts_with(&expected), "{why}");
    }
}

#[test]
fn one_that_ends_by_itself_takes_down_what_needs_it() {
    let mut server = server(
        "",
        &["phone 1.0.0: contacts@^1", "contacts 1.4.0", "chat 1.0.0"],
    );
    server.ensure(&name("phone")).expect("started");
    server.ensure(&name("chat")).expect("started");
    server.changed();
    server.ends("contacts", "too slow");
    assert_eq!(server.alive(), ["chat"]);
    let expected = [
        "phone failed: `phone` needs `contacts`",
        "contacts failed: too slow",
    ];
    assert_eq!(server.changed(), expected);
    let failed = ResourceState::Failed("too slow".to_owned());
    assert_eq!(server.state(&name("contacts")), failed);
}

#[test]
fn a_package_that_is_gone_runs_until_it_stops() {
    let mut server = server("", &["phone 1.0.0"]);
    let phone = name("phone");
    server.ensure(&phone).expect("started");
    server.install(store(&[]));
    assert_eq!(server.state(&phone), ResourceState::Started);
    server.stop_all();
    server.install(store(&[]));
    assert_eq!(server.state(&phone), ResourceState::Absent);
    assert!(server.ensure(&phone).is_err());
    assert_eq!(
        server.state(&phone),
        ResourceState::Absent,
        "a word is no resource"
    );
}

const DECLARES: &str = "phone 1.0.0| capabilities = [\"game.spawn\", \"players.admin\", \
     \"net.trigger\", \"game.write\"]\n\
     [[commands]]\nname = \"hang\"\nrestricted = true\n[[commands]]\nname = \"dial\"\n";

#[test]
fn a_resource_gets_what_it_declares_or_does_not_start() {
    // Developer mode gives `players.admin`, everybody has `net.trigger`, and `game.write` is for
    // the other side.
    let mut ungranted = server(
        "[capabilities.phone]\ngrant = [\"command.hangup\"]\n",
        &[DECLARES],
    );
    let error = ungranted.ensure(&name("phone")).unwrap_err().to_string();
    assert!(
        error.contains("not granted: game.spawn, command.hang"),
        "{error}"
    );
    assert!(ungranted.alive().is_empty());
    // What the message shows is pasted into the file as it is.
    let (_, table) = error.split_once("can allow it:\n").expect("what to add");
    let lines = "[capabilities.phone]\ngrant = [\"game.spawn\", \"command.hang\"]\n";
    assert_eq!(table, lines);

    let mut granted = server(table, &[DECLARES]);
    granted.ensure(&name("phone")).expect("started");
    let given = &granted.backend().given[0];
    assert!(given.grants(Capability::GameSpawn) && given.grants_command("hang"));
    assert!(!given.grants(Capability::GameWrite));
    assert!(!given.grants(Capability::KvpWrite), "it did not ask");

    let revoked = format!("{lines}revoke = [\"game.spawn\"]\n");
    let error = server(&revoked, &[DECLARES]).ensure(&name("phone"));
    let error = error.unwrap_err().to_string();
    assert!(error.contains("not granted: game.spawn. "), "{error}");
}

#[test]
fn a_production_server_wants_a_signature_and_its_own_limits() {
    let policy = policy("", ResourceMode::Strict);
    let mut server = Lifecycle::new(Scripts::default(), policy);
    server.install(store(&["phone 1.0.0"]));
    let error = server.ensure(&name("phone")).unwrap_err().to_string();
    assert_eq!(error, "phone 1.0.0 may not start: it is not signed");

    let hungry = ["phone 1.0.0| [limits]\nmemory_mb = 64"];
    let error = self::server("", &hungry)
        .ensure(&name("phone"))
        .unwrap_err();
    let error = error.to_string();
    let (_, table) = error.split_once("can allow it:\n").expect("what to add");
    assert_eq!(table, "[resources]\nmax_memory_mb = 64");
    let mut allowed = self::server(table, &hungry);
    allowed.ensure(&name("phone")).expect("started");
}
