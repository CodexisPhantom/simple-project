//! What has to start before a resource, in which version and in which order (scripting.md §4.1).

use std::collections::BTreeMap;
use std::fmt;

use semver::{Version, VersionReq};
use thiserror::Error;

use crate::manifest::ResourceName;
use crate::store::{Installed, Store};

/// A version somebody asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Want {
    /// The package that asks, as `name version`.
    pub by: String,
    /// What it asks for.
    pub req: VersionReq,
}

impl fmt::Display for Want {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} wants {}", self.by, self.req)
    }
}

/// Why there is no order.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum OrderError {
    /// No version of it is installed.
    #[error("`{name}` is not installed{}", list("; ", wants))]
    Missing {
        /// The resource.
        name: ResourceName,
        /// Who needs it. Nobody, when the operator asked for it.
        wants: Vec<Want>,
    },
    /// No installed version, or not the one that runs, is right for everybody.
    #[error("no version of `{name}` fits: there is {}{}", versions(there, *runs), list("; ", wants))]
    Conflict {
        /// The resource.
        name: ResourceName,
        /// The versions there are.
        there: Vec<Version>,
        /// Whether that is the one that runs, which stays.
        runs: bool,
        /// What is asked.
        wants: Vec<Want>,
    },
    /// Resources that depend on each other.
    #[error("resources that need each other cannot start: {}", chain(.0))]
    Cycle(
        /// Each needs the next, and the last is the first again.
        Vec<ResourceName>,
    ),
}

fn list(before: &str, wants: &[Want]) -> String {
    let wants: Vec<_> = wants.iter().map(Want::to_string).collect();
    match wants.is_empty() {
        true => String::new(),
        false => format!("{before}{}", wants.join(", ")),
    }
}

fn versions(there: &[Version], runs: bool) -> String {
    let there: Vec<_> = there.iter().map(Version::to_string).collect();
    let runs = if runs { ", which runs" } else { "" };
    format!("{}{runs}", there.join(", "))
}

fn chain(names: &[ResourceName]) -> String {
    let names: Vec<_> = names.iter().map(|name| format!("`{name}`")).collect();
    names.join(" needs ")
}

/// The packages to start for `root`, each after all it depends on, and `root` at the end. What is
/// in `running` stays as it is.
///
/// Of each resource, that is the newest version that is right for all that depend on it here. A
/// requirement of a version that was looked at and not taken counts too, so in rare cases there
/// is a conflict where another combination would do.
pub fn start_order(
    store: &Store,
    root: &ResourceName,
    running: &BTreeMap<ResourceName, Version>,
) -> Result<Vec<Installed>, OrderError> {
    let mut wants: BTreeMap<&ResourceName, Vec<Want>> = BTreeMap::new();
    let chosen = loop {
        let before = wants.values().map(Vec::len).sum::<usize>();
        let chosen = choose(store, root, running, &mut wants)?;
        // Each round adds a requirement or is the last one.
        if wants.values().map(Vec::len).sum::<usize>() == before {
            break chosen;
        }
    };
    for (name, version) in running {
        let wants = wants.get(name).map_or(&[][..], Vec::as_slice);
        if !wants.iter().all(|want| want.req.matches(version)) {
            return Err(OrderError::Conflict {
                name: name.clone(),
                there: vec![version.clone()],
                runs: true,
                wants: wants.to_vec(),
            });
        }
    }
    let mut order = Order {
        chosen: &chosen,
        path: Vec::new(),
        order: Vec::new(),
    };
    order.visit(root)?;
    Ok(order.order.into_iter().cloned().collect())
}

type Chosen<'a> = BTreeMap<&'a ResourceName, &'a Installed>;

/// Takes a version of everything `root` needs, and notes who asked for what.
fn choose<'a>(
    store: &'a Store,
    root: &'a ResourceName,
    running: &BTreeMap<ResourceName, Version>,
    wants: &mut BTreeMap<&'a ResourceName, Vec<Want>>,
) -> Result<Chosen<'a>, OrderError> {
    let mut chosen = Chosen::new();
    let mut open = vec![root];
    while let Some(name) = open.pop() {
        if chosen.contains_key(name) || running.contains_key(name) {
            continue;
        }
        let asked = wants.get(name).map_or(&[][..], Vec::as_slice);
        let installed = newest(store, name, asked)?;
        chosen.insert(name, installed);
        for dependency in &installed.package.manifest.dependencies {
            let want = Want {
                by: format!("{name} {}", installed.version()),
                req: dependency.req.clone(),
            };
            let asked = wants.entry(&dependency.name).or_default();
            if !asked.contains(&want) {
                asked.push(want);
            }
            open.push(&dependency.name);
        }
    }
    Ok(chosen)
}

fn newest<'a>(
    store: &'a Store,
    name: &ResourceName,
    wants: &[Want],
) -> Result<&'a Installed, OrderError> {
    let fits = |it: &&Installed| wants.iter().all(|want| want.req.matches(it.version()));
    if let Some(newest) = store.versions(name).rev().find(fits) {
        return Ok(newest);
    }
    let (name, wants) = (name.clone(), wants.to_vec());
    let there: Vec<_> = store
        .versions(&name)
        .map(|it| it.version().clone())
        .collect();
    if there.is_empty() {
        return Err(OrderError::Missing { name, wants });
    }
    Err(OrderError::Conflict {
        name,
        there,
        runs: false,
        wants,
    })
}

/// A walk that goes to the end of what a resource needs before it notes the resource.
struct Order<'a> {
    chosen: &'a Chosen<'a>,
    /// From `root` to where the walk is.
    path: Vec<&'a ResourceName>,
    order: Vec<&'a Installed>,
}

impl<'a> Order<'a> {
    fn visit(&mut self, name: &'a ResourceName) -> Result<(), OrderError> {
        // One that runs is not among the chosen.
        let Some(installed) = self.chosen.get(name) else {
            return Ok(());
        };
        if self.order.iter().any(|it| it.name() == name) {
            return Ok(());
        }
        if let Some(start) = self.path.iter().position(|it| *it == name) {
            let circle = self.path[start..].iter().chain([&name]);
            return Err(OrderError::Cycle(circle.map(|it| (*it).clone()).collect()));
        }
        self.path.push(name);
        for dependency in &installed.package.manifest.dependencies {
            self.visit(&dependency.name)?;
        }
        self.path.pop();
        self.order.push(installed);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
