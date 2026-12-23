//! Which files are tests, and the packages they need.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;

use sixm_resources::order::start_order;
use sixm_resources::{Config, Installed, Limits, MANIFEST_ENTRY_PATH, ResourcePackage, Store};
use sixm_security::capability::Side;

use crate::Error;

/// The folder of the tests in a resource.
const FOLDER: &str = "tests";
/// How the name of one ends.
const SUFFIX: &str = "_spec.lua";

/// A file of tests.
#[derive(Debug)]
pub struct SpecFile {
    pub side: Side,
    /// Inside the resource, as in `tests/server_spec.lua`.
    pub path: String,
    pub source: String,
}

/// The tests of the resource in `root`, by name. That order is the same on every machine.
pub fn specs(root: &Path) -> Result<Vec<SpecFile>, Error> {
    let folder = root.join(FOLDER);
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Err(Error::NoSpecs(folder)),
        Err(source) => {
            return Err(Error::Read {
                path: folder,
                source,
            });
        }
    };
    let names = entries.flatten().map(|entry| entry.file_name());
    let names = names.filter_map(|name| name.into_string().ok());
    let mut names: Vec<_> = names.filter(|name| name.ends_with(SUFFIX)).collect();
    names.sort_unstable();
    if names.is_empty() {
        return Err(Error::NoSpecs(folder));
    }
    let files = names.into_iter().map(|name| {
        let path = folder.join(&name);
        let side = match &name {
            name if name.starts_with("server") => Side::Server,
            name if name.starts_with("client") => Side::Client,
            _ => return Err(Error::NoSide(path)),
        };
        let source = fs::read_to_string(&path).map_err(|source| Error::Read { path, source })?;
        let path = format!("{FOLDER}/{name}");
        Ok(SpecFile { side, path, source })
    });
    files.collect()
}

/// The resource in `root` and all it depends on, in the order they start. What it depends on is in
/// a folder beside it with the name of that resource.
pub fn packages(root: &Path) -> Result<Vec<Arc<ResourcePackage>>, Error> {
    let config = Config::default();
    let main = Installed::read(root, &config)?;
    let name = main.name().clone();
    let root = fs::canonicalize(root).map_err(|source| {
        let path = root.to_owned();
        Error::Read { path, source }
    })?;
    let mut store = Store::default();
    let mut found = vec![main];
    while let Some(installed) = found.pop() {
        for dependency in &installed.package.manifest.dependencies {
            let folder = root.parent().map(|it| it.join(dependency.name.as_str()));
            let folder = folder.filter(|it| it.join(MANIFEST_ENTRY_PATH).is_file());
            // One that is missing is named by the order.
            if let Some(folder) = folder.filter(|_| !store.has(&dependency.name)) {
                let is_waiting = found.iter().any(|it| *it.name() == dependency.name);
                if !is_waiting {
                    found.push(Installed::read(&folder, &config)?);
                }
            }
        }
        if !store.has(installed.name()) {
            let mut package = (*installed.package).clone();
            // A test must not fail because the machine is busy. What a resource costs is for resmon.
            package.manifest.limits.cpu_ms_per_tick = Limits::default().cpu_ms_per_tick;
            store.insert(package, installed.signature)?;
        }
    }
    let order = start_order(&store, &name, &BTreeMap::new())?;
    Ok(order.into_iter().map(|it| it.package).collect())
}
