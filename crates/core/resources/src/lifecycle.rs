//! Which resources run: starting one with all it depends on, stopping it, and what is left when
//! that fails (scripting.md §9).
//!
//! What a resource depends on runs for as long as it does. So a start that fails takes back what
//! it started, and nothing stops while something else needs it.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use semver::Version;
use sixm_security::ResourceMode;
use sixm_security::capability::{CapabilitySet, Grant, GrantRule, MissingGrants, Side};
use sixm_security::{ResourceId, SigningKey};
use thiserror::Error;

pub use self::reload::Reload;
use crate::config::Config;
use crate::config::server_toml::Action;
use crate::error::Error;
use crate::manifest::{LimitCaps, Manifest, ResourceName};
use crate::order::{OrderError, start_order};
use crate::package::ResourcePackage;
use crate::package::digest::{Digest, hex_encode};
use crate::store::{Installed, Store};
use crate::transfer::{NotOffered, Offer};
use crate::trust::{TrustPolicy, Trusted};

/// How much of a digest the operator sees: enough to tell two packages apart.
const DIGEST_CHARS: usize = 12;

/// Runs the scripts of resources. The scripting host is one.
pub trait Backend {
    /// Reads the scripts of a package without running them, and says what is wrong with them.
    fn check(&mut self, package: &ResourcePackage) -> Result<(), String>;

    /// Starts the scripts of a package. When that fails, nothing of the resource may be left.
    fn start(
        &mut self,
        package: &Arc<ResourcePackage>,
        capabilities: CapabilitySet,
    ) -> Result<ResourceId, String>;

    /// Stops a resource. One that ended by itself is no error.
    fn stop(&mut self, id: ResourceId);

    /// The resources that ended by themselves since the last call, and why.
    fn take_ended(&mut self) -> Vec<(ResourceId, String)>;

    /// Takes note of the state of a resource, for the scripts that ask.
    fn note(&mut self, name: &ResourceName, state: &ResourceState);
}

/// Where a resource is in its life.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ResourceState {
    /// It is not installed.
    #[default]
    Absent,
    /// Its scripts are being loaded.
    Starting,
    /// It runs.
    Started,
    /// It is being taken down.
    Stopping,
    /// It is installed, and does not run.
    Stopped,
    /// It could not start or go on, and this is why.
    Failed(String),
}

/// What the operator allows.
#[derive(Clone, Debug)]
pub struct Policy {
    /// Developer mode starts unsigned packages and grants most of what a manifest declares.
    pub mode: ResourceMode,
    /// `grant` and `revoke`, in order.
    pub grants: Vec<(ResourceName, GrantRule)>,
    /// Whose packages may run.
    pub trust: TrustPolicy,
    /// How far `[limits]` may go.
    pub limit_caps: LimitCaps,
}

/// Why a resource did not start, or did not stop.
#[derive(Debug, Error)]
pub enum LifecycleError {
    /// Something it depends on is not there, or cannot be put in an order.
    #[error(transparent)]
    Order(#[from] OrderError),
    /// The operator does not allow it.
    #[error(transparent)]
    Refused(#[from] Error),
    /// It asks for more than it was granted.
    #[error("`{resource}` may not start: {missing}. server.toml can allow it:\n{}", missing.grant_table(resource.as_str()))]
    NotGranted {
        /// The resource.
        resource: ResourceName,
        /// All it lacks.
        missing: MissingGrants,
    },
    /// Its scripts could not be started.
    #[error("{0}")]
    Scripts(String),
    /// What it depends on failed.
    #[error("`{resource}` needs `{dependency}`, which failed: {why}")]
    Dependency {
        /// The resource.
        resource: ResourceName,
        /// The one it needs.
        dependency: ResourceName,
        /// What happened to that one.
        why: String,
    },
    /// Others would lose what they depend on.
    #[error(
        "`{resource}` is needed by {}; `stop {resource} --force` stops them too",
        names(dependents)
    )]
    Needed {
        /// The resource.
        resource: ResourceName,
        /// Those that run and need it.
        dependents: Vec<ResourceName>,
    },
    /// It does not run.
    #[error("`{0}` does not run")]
    NotRunning(ResourceName),
}

fn names(names: &[ResourceName]) -> String {
    let names: Vec<_> = names.iter().map(|name| format!("`{name}`")).collect();
    names.join(", ")
}

/// What happened to a resource, for the operator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// It runs.
    Started {
        /// The resource.
        resource: ResourceName,
        /// The version that runs.
        version: Version,
        /// The digest of its package.
        digest: Digest,
        /// Who vouches for it.
        trusted: Trusted,
    },
    /// It does not run any more.
    Stopped(ResourceName),
    /// It ended by itself, or what it depends on did.
    Failed(ResourceName, String),
}

impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Started {
                resource,
                version,
                digest,
                trusted,
            } => {
                let digest = hex_encode(digest);
                write!(
                    f,
                    "{resource} {version} started, sha256:{digest:.DIGEST_CHARS$}, {trusted}"
                )
            }
            Self::Stopped(resource) => write!(f, "{resource} stopped"),
            Self::Failed(resource, why) => write!(f, "{resource} failed: {why}"),
        }
    }
}

struct Started {
    id: ResourceId,
    installed: Installed,
}

impl Started {
    fn name(&self) -> &ResourceName {
        self.installed.name()
    }

    fn needs(&self, name: &ResourceName) -> bool {
        let mut dependencies = self.installed.package.manifest.dependencies.iter();
        dependencies.any(|dependency| dependency.name == *name)
    }
}

/// The resources of a server.
pub struct Lifecycle<B> {
    backend: B,
    policy: Policy,
    store: Store,
    states: BTreeMap<ResourceName, ResourceState>,
    /// In the order they started, so each comes after all it depends on.
    running: Vec<Started>,
    changes: Vec<Change>,
}

impl<B: Backend> Lifecycle<B> {
    /// Nothing runs yet, and nothing is installed.
    pub fn new(backend: B, policy: Policy) -> Self {
        Self {
            backend,
            policy,
            store: Store::default(),
            states: BTreeMap::new(),
            running: Vec::new(),
            changes: Vec::new(),
        }
    }

    /// What runs the scripts.
    pub fn backend(&mut self) -> &mut B {
        &mut self.backend
    }

    /// Takes what is installed now. A resource that runs goes on with the package it has.
    pub fn install(&mut self, store: Store) {
        let gone = |name: &&ResourceName| !store.has(name) && self.package(name).is_none();
        let gone: Vec<_> = self.states.keys().filter(gone).cloned().collect();
        for name in gone {
            self.set(&name, ResourceState::Absent);
            self.states.remove(&name);
        }
        for name in store.names() {
            if !self.states.contains_key(name) {
                self.set(name, ResourceState::Stopped);
            }
        }
        self.store = store;
    }

    /// Where a resource is in its life.
    pub fn state(&self, name: &ResourceName) -> ResourceState {
        self.states.get(name).cloned().unwrap_or_default()
    }

    /// The package a resource runs from.
    pub fn package(&self, name: &ResourceName) -> Option<&Arc<ResourcePackage>> {
        let started = self.running.iter().find(|it| it.name() == name);
        started.map(|it| &it.installed.package)
    }

    /// Whether anything that is installed or runs has a page (`ui_page`), started or not.
    pub fn has_pages(&self) -> bool {
        let installed = self.store.names().flat_map(|it| self.store.versions(it));
        let running = self.running.iter().map(|it| &it.installed);
        installed
            .chain(running)
            .any(|it| it.package.manifest.ui_page.is_some())
    }

    /// What clients get of the resources that run (scripting.md §4.6), and which of them they do
    /// without. `identity` is the key of the server's certificate.
    pub fn offer(
        &self,
        identity: Option<&SigningKey>,
        config: &Config,
    ) -> (Offer, Vec<NotOffered>) {
        let mut refused = Vec::new();
        let mut packages = Vec::new();
        for Started { installed, .. } in &self.running {
            let manifest = &installed.package.manifest;
            match self.policy.granted(manifest, Side::Client) {
                Ok(capabilities) => packages.push((installed.clone(), capabilities)),
                Err(error) => refused.push(NotOffered {
                    resource: manifest.name.clone(),
                    why: error.to_string(),
                }),
            }
        }
        Offer::new(packages, refused, &self.policy.trust, identity, config)
    }

    /// What happened since the last call, in order.
    pub fn take_changes(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.changes)
    }

    /// Does what `server.toml`, the console or a script says.
    pub fn act(&mut self, action: Action, name: &ResourceName) -> Result<(), LifecycleError> {
        match action {
            Action::Ensure => self.ensure(name),
            Action::Start => self.start(name),
            Action::Stop => self.stop(name, false),
            Action::Restart => self.restart(name),
        }
    }

    /// Starts a resource that does not run, after all it depends on.
    pub fn ensure(&mut self, name: &ResourceName) -> Result<(), LifecycleError> {
        match self.package(name) {
            Some(_) => Ok(()),
            None => self.start_with_dependencies(name),
        }
    }

    /// Starts a resource, and one that runs again.
    pub fn start(&mut self, name: &ResourceName) -> Result<(), LifecycleError> {
        match self.package(name) {
            Some(_) => self.restart(name),
            None => self.start_with_dependencies(name),
        }
    }

    /// Stops a resource. One that others need stops only with `force`, and they stop first.
    pub fn stop(&mut self, name: &ResourceName, force: bool) -> Result<(), LifecycleError> {
        let mut order = self.order_for_stop(name)?;
        if order.len() > 1 && !force {
            order.pop();
            return Err(LifecycleError::Needed {
                resource: name.clone(),
                dependents: order,
            });
        }
        for name in &order {
            self.stop_one(name, ResourceState::Stopped);
        }
        Ok(())
    }

    /// Stops a resource and starts it again from what is installed now. Those that need it stop
    /// before and start after it. The error is the first one, and the others are in the states.
    pub fn restart(&mut self, name: &ResourceName) -> Result<(), LifecycleError> {
        let mut order = self.order_for_stop(name)?;
        for name in &order {
            self.stop_one(name, ResourceState::Stopped);
        }
        order.reverse();
        let mut result = Ok(());
        for name in &order {
            let lost = self.lost_dependency(name, &order);
            let started = match lost {
                Some(error) => {
                    self.set(name, ResourceState::Failed(error.to_string()));
                    Err(error)
                }
                // It may run already, for another one that now needs it.
                None => self.ensure(name),
            };
            result = result.and(started);
        }
        result
    }

    /// Stops everything, those that depend on others first.
    pub fn stop_all(&mut self) {
        while let Some(last) = self.running.last() {
            let name = last.name().clone();
            self.stop_one(&name, ResourceState::Stopped);
        }
    }

    /// Finds out which resources ended by themselves. What depended on them ends too.
    pub fn sweep(&mut self) {
        for (id, why) in self.backend.take_ended() {
            let Some(ended) = self.running.iter().find(|it| it.id == id) else {
                continue;
            };
            let ended = ended.name().clone();
            for name in self.order_for_stop(&ended).unwrap_or_default() {
                let why = match name == ended {
                    true => why.clone(),
                    false => format!("`{name}` needs `{ended}`, which failed: {why}"),
                };
                self.stop_one(&name, ResourceState::Failed(why));
            }
        }
    }

    /// All that have to stop for `name` to stop, and `name` at the end.
    pub fn order_for_stop(&self, name: &ResourceName) -> Result<Vec<ResourceName>, LifecycleError> {
        if self.package(name).is_none() {
            return Err(LifecycleError::NotRunning(name.clone()));
        }
        let mut order = vec![name.clone()];
        // A resource started after all it needs, so one look at each is enough.
        for started in &self.running {
            if order.iter().any(|name| started.needs(name)) {
                order.push(started.name().clone());
            }
        }
        order.reverse();
        Ok(order)
    }

    fn start_with_dependencies(&mut self, name: &ResourceName) -> Result<(), LifecycleError> {
        let versions = self.running.iter().map(|started| {
            let manifest = &started.installed.package.manifest;
            (manifest.name.clone(), manifest.version.clone())
        });
        let order = match start_order(&self.store, name, &versions.collect()) {
            Ok(order) => order,
            Err(error) => {
                // Whatever somebody types does not become a resource.
                if self.store.has(name) {
                    self.set(name, ResourceState::Failed(error.to_string()));
                }
                return Err(error.into());
            }
        };
        let before = self.running.len();
        for installed in order {
            let Err(error) = self.start_one(&installed) else {
                continue;
            };
            while let Some(started) = self.running.get(before..).and_then(<[_]>::last) {
                let started = started.name().clone();
                self.stop_one(&started, ResourceState::Stopped);
            }
            let failed = installed.name();
            self.set(failed, ResourceState::Failed(error.to_string()));
            if failed == name {
                return Err(error);
            }
            let error = LifecycleError::Dependency {
                resource: name.clone(),
                dependency: failed.clone(),
                why: error.to_string(),
            };
            self.set(name, ResourceState::Failed(error.to_string()));
            return Err(error);
        }
        Ok(())
    }

    fn start_one(&mut self, installed: &Installed) -> Result<(), LifecycleError> {
        let package = &installed.package;
        let manifest = &package.manifest;
        self.set(&manifest.name, ResourceState::Starting);
        let (trusted, capabilities) = self.policy.admit(installed)?;
        let started = self.backend.start(package, capabilities);
        let id = started.map_err(LifecycleError::Scripts)?;
        self.running.push(Started {
            id,
            installed: installed.clone(),
        });
        self.changes.push(Change::Started {
            resource: manifest.name.clone(),
            version: manifest.version.clone(),
            digest: package.digest,
            trusted,
        });
        self.set(&manifest.name, ResourceState::Started);
        Ok(())
    }

    /// Stops one that nothing needs any more.
    fn stop_one(&mut self, name: &ResourceName, then: ResourceState) {
        let Some(index) = self.running.iter().position(|it| it.name() == name) else {
            return;
        };
        self.set(name, ResourceState::Stopping);
        let started = self.running.remove(index);
        self.backend.stop(started.id);
        self.changes.push(match &then {
            ResourceState::Failed(why) => Change::Failed(name.clone(), why.clone()),
            _ => Change::Stopped(name.clone()),
        });
        self.set(name, then);
    }

    /// Whether one of `restarted` that `name` needs did not come back. To try it once more would
    /// only fail again.
    fn lost_dependency(
        &self,
        name: &ResourceName,
        restarted: &[ResourceName],
    ) -> Option<LifecycleError> {
        let installed = self.store.versions(name).next_back()?;
        let mut dependencies = installed.package.manifest.dependencies.iter();
        dependencies.find_map(|dependency| {
            let dependency = &dependency.name;
            match self.states.get(dependency) {
                Some(ResourceState::Failed(why)) if restarted.contains(dependency) => {
                    Some(LifecycleError::Dependency {
                        resource: name.clone(),
                        dependency: dependency.clone(),
                        why: why.clone(),
                    })
                }
                _ => None,
            }
        })
    }

    fn set(&mut self, name: &ResourceName, state: ResourceState) {
        self.backend.note(name, &state);
        self.states.insert(name.clone(), state);
    }
}

impl Policy {
    /// Who vouches for a package that may run, and what it may do.
    fn admit(&self, installed: &Installed) -> Result<(Trusted, CapabilitySet), LifecycleError> {
        let Installed { package, signature } = installed;
        let trusted = self.trust.check(package, signature.as_ref(), self.mode)?;
        self.limit_caps.check(&package.manifest.limits)?;
        Ok((trusted, self.capabilities(&package.manifest)?))
    }

    /// What a resource gets, which is all it declares or an error. A restricted command is
    /// something it declares. It may also run the ones of others that the operator grants it, such
    /// as a chat does for its players.
    fn capabilities(&self, manifest: &Manifest) -> Result<CapabilitySet, LifecycleError> {
        let mut effective = self.granted(manifest, Side::Server)?;
        let rules = self.rules(manifest);
        rules
            .iter()
            .filter(|rule| matches!(rule.grant, Grant::Command(_)))
            .for_each(|rule| effective.apply(rule));
        Ok(effective)
    }

    /// What a manifest declares for `side`, or an error when the operator does not grant all of it.
    fn granted(&self, manifest: &Manifest, side: Side) -> Result<CapabilitySet, LifecycleError> {
        let declared = manifest.declared(side);
        let granted = CapabilitySet::granted(&declared, side, self.mode, &self.rules(manifest));
        CapabilitySet::effective(&declared, &granted).map_err(|missing| {
            LifecycleError::NotGranted {
                resource: manifest.name.clone(),
                missing,
            }
        })
    }

    fn rules(&self, manifest: &Manifest) -> Vec<GrantRule> {
        let rules = self.grants.iter();
        let rules = rules.filter(|(name, _)| *name == manifest.name);
        rules.map(|(_, rule)| rule.clone()).collect()
    }
}

mod reload;
#[cfg(test)]
mod tests;
