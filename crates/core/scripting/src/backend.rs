//! What runs the scripts of resources, whatever they are written in (scripting.md §11).
//!
//! [`LuaHost`] is the only one that ships. Whatever comes next, a WebAssembly host first, has to do
//! the same, and `tests/backends` holds every one of them to it.

use sixm_resources::Backend;
use sixm_security::ResourceId;

use crate::api::{ErrorKind, HostError, HostResult, Payload, PlayerId};
use crate::budget::TickReport;
use crate::host::LuaHost;
use crate::profiler::ResourceProfile;
use crate::running::Resource;

/// What a program needs of the host of its scripts. A [`Lifecycle`](sixm_resources::Lifecycle)
/// starts and stops the resources, through [`Backend`].
///
/// It speaks the types of `wit/api` and no others, and can be a trait object.
pub trait ScriptBackend: Backend {
    /// One tick of a server, or one frame of a client: what is due runs, within the slice.
    fn tick(&mut self) -> TickReport;

    /// Fires an event in one resource. Its handlers run in the next tick, in the order they were
    /// added, and one that fails does not keep the others from it. `source` is the client that sent
    /// it, `None` for this side.
    fn dispatch_event(
        &mut self,
        resource: ResourceId,
        event: &str,
        payload: &Payload,
        source: Option<PlayerId>,
    ) -> HostResult<()>;

    /// Calls an export at once. The arguments have the names of the manifest, or their positions
    /// from `1`, and the answer has the one field `result`, or none.
    fn call_export(
        &mut self,
        resource: ResourceId,
        name: &str,
        args: Payload,
    ) -> HostResult<Payload>;

    /// Runs a line of the console, or of a player, as the command it names. The handler runs in
    /// the next tick.
    fn run_command(&mut self, source: Option<PlayerId>, line: &str) -> HostResult<()>;

    /// What each resource that runs costs, in the order they started.
    fn snapshot(&self) -> Vec<ResourceProfile>;
}

impl LuaHost {
    pub(crate) fn resource(&self, id: ResourceId) -> HostResult<Resource> {
        let gone = || HostError::new(ErrorKind::NotStarted, format!("resource {} is gone", id.0));
        self.running().get(id).ok_or_else(gone)
    }
}

impl ScriptBackend for LuaHost {
    fn tick(&mut self) -> TickReport {
        self.tick()
    }

    fn dispatch_event(
        &mut self,
        resource: ResourceId,
        event: &str,
        payload: &Payload,
        source: Option<PlayerId>,
    ) -> HostResult<()> {
        let Resource { caller, .. } = self.resource(resource)?;
        self.served.events.fire(&caller, event, payload, source)
    }

    fn call_export(
        &mut self,
        resource: ResourceId,
        name: &str,
        args: Payload,
    ) -> HostResult<Payload> {
        let target = self.resource(resource)?;
        let exports = &self.served.exports;
        let answer = exports.ask(self.running(), &target, name, args, None);
        self.take_faults();
        answer
    }

    fn run_command(&mut self, source: Option<PlayerId>, line: &str) -> HostResult<()> {
        LuaHost::run_command(self, source, line)
    }

    fn snapshot(&self) -> Vec<ResourceProfile> {
        self.profile()
    }
}
