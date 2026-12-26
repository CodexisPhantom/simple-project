//! The resources of a host that run. The functions of the host that lead from one resource to
//! another find it here.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use sixm_security::ResourceId;

use crate::call::Caller;
use crate::error::ScriptError;
use crate::vm::Vm;

/// A resource that runs.
#[derive(Clone)]
pub(crate) struct Resource {
    pub(crate) vm: Arc<Vm>,
    pub(crate) caller: Arc<Caller>,
}

/// The host owns it. What the states hold of it must be weak, or no state would ever go.
#[derive(Default)]
pub(crate) struct Running {
    resources: Mutex<BTreeMap<ResourceId, Resource>>,
    faults: Mutex<Vec<(ResourceId, ScriptError)>>,
    /// The number of the current tick.
    tick: AtomicU64,
}

impl Running {
    fn resources(&self) -> MutexGuard<'_, BTreeMap<ResourceId, Resource>> {
        let resources = self.resources.lock();
        resources.unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn add(&self, resource: Resource) {
        self.resources().insert(resource.caller.id(), resource);
    }

    pub(crate) fn remove(&self, id: ResourceId) -> Option<Resource> {
        self.resources().remove(&id)
    }

    pub(crate) fn get(&self, id: ResourceId) -> Option<Resource> {
        self.resources().get(&id).cloned()
    }

    pub(crate) fn named(&self, name: &str) -> Option<Resource> {
        let resources = self.resources();
        let mut resources = resources.values();
        let found = resources.find(|it| it.caller.resource().as_str() == name);
        found.cloned()
    }

    pub(crate) fn all(&self) -> Vec<Resource> {
        self.resources().values().cloned().collect()
    }

    /// How many run, and the bytes their states hold together. Without an allocation, for a tick.
    pub(crate) fn memory(&self) -> (usize, usize) {
        let resources = self.resources();
        let used = resources.values().map(|it| it.vm.used_memory()).sum();
        (resources.len(), used)
    }

    /// Shows each to `look`. It must not ask for another one.
    pub(crate) fn each(&self, mut look: impl FnMut(ResourceId, &Resource)) {
        for (&id, resource) in &*self.resources() {
            look(id, resource);
        }
    }

    pub(crate) fn tick(&self) -> u64 {
        self.tick.load(Ordering::Relaxed)
    }

    /// Counts a tick and returns its number.
    pub(crate) fn next_tick(&self) -> u64 {
        self.tick.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Notes what went wrong in a resource while another one ran it.
    pub(crate) fn note_fault(&self, id: ResourceId, error: ScriptError) {
        let faults = self.faults.lock();
        let mut faults = faults.unwrap_or_else(PoisonError::into_inner);
        faults.push((id, error));
    }

    pub(crate) fn take_faults(&self) -> Vec<(ResourceId, ScriptError)> {
        let faults = self.faults.lock();
        std::mem::take(&mut *faults.unwrap_or_else(PoisonError::into_inner))
    }
}
