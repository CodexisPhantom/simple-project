//! The installed packages: every folder and `.sixm` archive of the store root that holds one, by name
//! and version.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use semver::Version;

use crate::bundle::{ARCHIVE_EXTENSION, read_archive};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::manifest::ResourceName;
use crate::package::ResourcePackage;
use crate::package::loader::load_dir_with_config;
use crate::signature::PackageSignature;

pub mod cache;

pub use cache::Cache;

/// A package with its signature, if it has one. Neither is trusted yet.
#[derive(Debug, Clone)]
pub struct Installed {
    /// What the folder or archive held when it was read.
    pub package: Arc<ResourcePackage>,
    /// Its `resource.sig`.
    pub signature: Option<PackageSignature>,
}

impl Installed {
    /// Reads the package at `path`, which is a folder or a `.sixm` archive.
    pub fn read(path: &Path, config: &Config) -> Result<Self> {
        if path.is_file() {
            return read_archive(path, config);
        }
        let package = load_dir_with_config(path, config)?;
        let signature = PackageSignature::read(package.root.path())?;
        let package = Arc::new(package);
        Ok(Self { package, signature })
    }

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

/// A folder or archive of the store that holds no usable package.
#[derive(Debug)]
pub struct Unusable {
    /// Where it is.
    pub folder: PathBuf,
    /// What is wrong with it.
    pub error: Error,
}

impl Store {
    /// Reads every folder and archive in `config.store_root`. One that cannot be used is left out, and does not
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
        let is_archive = |path: &Path| {
            path.extension()
                .is_some_and(|it| it.eq_ignore_ascii_case(ARCHIVE_EXTENSION))
        };
        folders.retain(|path| path.is_dir() || is_archive(path));
        // Which of two packages with one version is left out must not depend on the disk.
        folders.sort();
        folders.splice(0..0, config.more_packages.iter().cloned());
        for folder in folders {
            let added = Installed::read(&folder, config).and_then(|it| store.add(it));
            if let Err(error) = added {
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
        let package = Arc::new(package);
        self.add(Installed { package, signature })
    }

    fn add(&mut self, installed: Installed) -> Result<()> {
        let (name, version) = (installed.name(), installed.version());
        let versions = self.packages.entry(name.clone()).or_default();
        if versions.contains_key(version) {
            return Err(Error::InstalledTwice {
                package: format!("{name} {version}"),
            });
        }
        versions.insert(version.clone(), installed);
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
