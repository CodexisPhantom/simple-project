//! Starting a resource again from what its author just saved (scripting.md §7.3).

use sixm_security::ResourceId;

use super::{Backend, Lifecycle, LifecycleError, Started};
use crate::manifest::ResourceName;
use crate::store::{Installed, Store};

/// How a reload ended.
#[derive(Debug)]
pub enum Reload {
    /// What is installed is what runs already.
    Unchanged,
    /// The new version runs, with all that need it.
    Done,
    /// The new version runs, but something that needs it did not start again.
    Partly(LifecycleError),
    /// The new version could not start. The one before runs, unless it failed too.
    Failed(LifecycleError),
}

impl<B: Backend> Lifecycle<B> {
    /// Starts a resource that runs again from the package in `store`. A mistake that can be seen
    /// without running a script leaves everything as it is. When the scripts fail, the package from
    /// before starts again, which only works if it kept its contents
    /// ([`Config::keep_contents`](crate::Config::keep_contents)).
    pub fn reload(&mut self, name: &ResourceName, store: Store) -> Result<Reload, LifecycleError> {
        let Some(before) = self.running.iter().find(|it| it.name() == name) else {
            return Err(LifecycleError::NotRunning(name.clone()));
        };
        let before = before.installed.clone();
        let Some(next) = store.versions(name).next_back().cloned() else {
            // Its folder is gone, or it holds no package at the moment.
            return Ok(Reload::Unchanged);
        };
        if next.package.digest == before.package.digest {
            return Ok(Reload::Unchanged);
        }
        if let Err(error) = self.check(&next) {
            return Ok(Reload::Failed(error));
        }
        let stopping = self.order_for_stop(name)?;
        self.install(store);
        let Err(error) = self.restart(name) else {
            return Ok(Reload::Done);
        };
        if self.package(name).is_some() {
            return Ok(Reload::Partly(error));
        }
        self.store.put_back(before);
        for name in stopping.iter().rev() {
            // What fails now has its reason in its state, and the first error counts.
            let _ = self.ensure(name);
        }
        Ok(Reload::Failed(error))
    }

    /// Everything that can go wrong with a package before one of its scripts runs.
    fn check(&mut self, installed: &Installed) -> Result<(), LifecycleError> {
        // Who vouches for it is said when it starts.
        let _ = self.policy.admit(installed)?;
        let checked = self.backend.check(&installed.package);
        checked.map_err(LifecycleError::Scripts)
    }

    /// Whether `id` names one that runs.
    pub fn runs(&self, id: ResourceId) -> bool {
        self.running.iter().any(|it| it.id == id)
    }

    /// The packages that run, in the order they started.
    pub fn running(&self) -> impl Iterator<Item = &Installed> {
        self.running
            .iter()
            .map(|Started { installed, .. }| installed)
    }
}
