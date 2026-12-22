//! Packages in folders, started and stopped in the order they need each other.

use std::path::PathBuf;
use std::sync::Arc;

use sixm_resources::{
    Backend, Config, Lifecycle, LimitCaps, Policy, ResourceName, ResourcePackage, ResourceState,
    Store, TrustPolicy,
};
use sixm_security::ResourceId;
use sixm_security::admission::AdmissionMode;
use sixm_security::capability::CapabilitySet;

/// A store of its own, removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let name = format!("sixm-lifecycle-{}", std::process::id());
        Self(std::env::temp_dir().join(name))
    }

    fn write(&self, folder: &str, manifest: &str) {
        let folder = self.0.join("resources").join(folder);
        std::fs::create_dir_all(&folder).expect("a folder");
        let text = format!("manifest_version = 1\nversion = \"1.0.0\"\n{manifest}");
        std::fs::write(folder.join("resource.toml"), text).expect("a manifest");
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct Log(Vec<String>);

impl Backend for Log {
    fn check(&mut self, _: &ResourcePackage) -> Result<(), String> {
        Ok(())
    }

    fn start(
        &mut self,
        package: &Arc<ResourcePackage>,
        _: CapabilitySet,
    ) -> Result<ResourceId, String> {
        self.0.push(format!("start {}", package.manifest.name));
        Ok(ResourceId(self.0.len() as u32))
    }

    fn stop(&mut self, id: ResourceId) {
        let started = self.0[id.0 as usize - 1].replace("start", "stop");
        self.0.push(started);
    }

    fn take_ended(&mut self) -> Vec<(ResourceId, String)> {
        Vec::new()
    }

    fn note(&mut self, _: &ResourceName, _: &ResourceState) {}
}

#[test]
fn a_chain_stops_in_the_reverse_of_the_order_it_started_in() {
    let root = Folder::new();
    // The name counts, and not the folder.
    root.write("1", "name = \"phone\"\ndependencies = [\"contacts@^1\"]");
    root.write("2", "name = \"contacts\"\ndependencies = [\"db@^1\"]");
    root.write("3", "name = \"db\"");
    root.write("4", "name = \"db\"");
    root.write("5", "nmae = \"chat\"");
    let (store, unusable) = Store::read(&Config::for_root(&root.0));
    let folders = unusable
        .iter()
        .map(|it| it.folder.file_name().expect("a name"));
    assert_eq!(folders.collect::<Vec<_>>(), ["4", "5"], "{unusable:?}");

    let policy = Policy {
        mode: AdmissionMode::Developer,
        grants: Vec::new(),
        trust: TrustPolicy::default(),
        limit_caps: LimitCaps::default(),
    };
    let mut lifecycle = Lifecycle::new(Log::default(), policy);
    lifecycle.install(store);
    let name = |name: &str| ResourceName::parse(name).expect("a name");
    lifecycle.ensure(&name("phone")).expect("started");
    assert!(lifecycle.stop(&name("db"), false).is_err());
    lifecycle.stop(&name("db"), true).expect("stopped");
    let expected = [
        "start db",
        "start contacts",
        "start phone",
        "stop phone",
        "stop contacts",
        "stop db",
    ];
    assert_eq!(lifecycle.backend().0, expected);
}

#[test]
fn a_server_without_resources_has_an_empty_store() {
    let nowhere = std::env::temp_dir().join("sixm-no-such-folder");
    let (store, unusable) = Store::read(&Config::for_root(nowhere));
    assert!(unusable.is_empty() && store.names().next().is_none());
}
