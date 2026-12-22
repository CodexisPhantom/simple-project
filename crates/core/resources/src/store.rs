//! The installed packages: every folder of the store root that holds one, by name and version.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use semver::Version;

use crate::config::Config;
use crate::error::{Error, Result};
use crate::manifest::ResourceName;
use crate::package::ResourcePackage;
use crate::package::loader::load_dir_with_config;
use crate::signature::PackageSignature;

/// A package with its signature, if it has one. Neither is trusted yet.
#[derive(Debug, Clone)]
pub struct Installed {
    /// What the folder held when it was read.
    pub package: Arc<ResourcePackage>,
    /// Its `resource.sig`.
    pub signature: Option<PackageSignature>,
}

impl Installed {
    /// The name in its manifest.
    pub fn name(&self) -> &ResourceName {
        &self.package.manifest.name
    }

    /// The version in its manifest.
    pub fn version(&self) -> &Version {
        &self.package.manifest.version
    }
}

/// What can be started. A package is found by its manifest, not by the name of its folder.
#[derive(Debug, Clone, Default)]
pub struct Store {
    packages: BTreeMap<ResourceName, BTreeMap<Version, Installed>>,
}

/// A folder of the store that holds no usable package.
#[derive(Debug)]
pub struct Unusable {
    /// The folder.
    pub folder: PathBuf,
    /// What is wrong with it.
    pub error: Error,
}

impl Store {
    /// Reads every folder in `config.store_root`. One that cannot be used is left out, and does not
    /// keep the others from starting. A store that does not exist is empty.
    pub fn read(config: &Config) -> (Self, Vec<Unusable>) {
        let root = &config.store_root;
        let mut unusable = Vec::new();
        let mut store = Self::default();
        let mut folders: Vec<_> = match std::fs::read_dir(root) {
            Ok(entries) => entries.flatten().map(|entry| entry.path()).collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(source) => {
                let path = root.clone();
                let error = Error::ReadFile { path, source };
                let folder = root.clone();
                return (store, vec![Unusable { folder, error }]);
            }
        };
        folders.retain(|path| path.is_dir());
        // Which of two packages with one version is left out must not depend on the disk.
        folders.sort();
        for folder in folders {
            let read = load_dir_with_config(&folder, config).and_then(|package| {
                let signature = PackageSignature::read(package.root.path())?;
                store.insert(package, signature)
            });
            if let Err(error) = read {
                unusable.push(Unusable { folder, error });
            }
        }
        (store, unusable)
    }

    /// Adds a package. There is one per name and version.
    pub fn insert(
        &mut self,
        package: ResourcePackage,
        signature: Option<PackageSignature>,
    ) -> Result<()> {
        let (name, version) = (&package.manifest.name, &package.manifest.version);
        let versions = self.packages.entry(name.clone()).or_default();
        if versions.contains_key(version) {
            return Err(Error::InstalledTwice {
                package: format!("{name} {version}"),
            });
        }
        let package = Arc::new(package);
        let version = package.manifest.version.clone();
        versions.insert(version, Installed { package, signature });
        Ok(())
    }

    /// Makes a package the only version of its resource.
    pub(crate) fn put_back(&mut self, installed: Installed) {
        let versions = BTreeMap::from([(installed.version().clone(), installed.clone())]);
        self.packages.insert(installed.name().clone(), versions);
    }

    /// The versions of a resource, the lowest first.
    pub fn versions(&self, name: &ResourceName) -> impl DoubleEndedIterator<Item = &Installed> {
        self.packages
            .get(name)
            .into_iter()
            .flat_map(BTreeMap::values)
    }

    /// Whether any version of it is installed.
    pub fn has(&self, name: &ResourceName) -> bool {
        self.packages.contains_key(name)
    }

    /// What is installed, by name.
    pub fn names(&self) -> impl Iterator<Item = &ResourceName> {
        self.packages.keys()
    }
}

/// Packages that are only a manifest, for the tests of this crate.
#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;

    use super::Store;
    use crate::manifest::{Manifest, ResourceName};
    use crate::package::{PackageRoot, ResourcePackage};

    pub(crate) fn name(name: &str) -> ResourceName {
        ResourceName::parse(name).expect("a name")
    }

    /// `phone 1.0.0: contacts@^1 sms@*` is a package with two dependencies. What follows a `|` goes
    /// into its manifest.
    pub(crate) fn package(line: &str) -> ResourcePackage {
        let (line, more) = line.split_once('|').unwrap_or((line, ""));
        let (id, needs) = line.split_once(':').unwrap_or((line, ""));
        let (name, version) = id.trim().split_once(' ').expect("a name and a version");
        let needs: Vec<_> = needs.split_whitespace().collect();
        let text = format!(
            "manifest_version = 1\nname = \"{name}\"\nversion = \"{version}\"\n\
             dependencies = {needs:?}\n{more}"
        );
        ResourcePackage {
            manifest: Manifest::parse(&text).expect("a manifest"),
            root: PackageRoot::from_canonical(PathBuf::new()),
            digest: [0xab; 32],
            files: Vec::new(),
            manifest_raw: text.into_bytes(),
            contents: std::collections::BTreeMap::new(),
        }
    }

    pub(crate) fn store(lines: &[&str]) -> Store {
        let mut store = Store::default();
        for line in lines {
            store.insert(package(line), None).expect("inserted");
        }
        store
    }

    #[test]
    fn there_is_one_package_per_version() {
        let mut store = store(&["phone 1.0.0", "phone 1.2.0", "phone 1.10.0"]);
        let phone = name("phone");
        let versions = store.versions(&phone).map(|it| it.version().to_string());
        assert_eq!(versions.collect::<Vec<_>>(), ["1.0.0", "1.2.0", "1.10.0"]);

        let error = store.insert(package("phone 1.2.0"), None).unwrap_err();
        assert!(error.to_string().contains("phone 1.2.0"), "{error}");
        assert!(!store.has(&name("sms")));
    }
}
