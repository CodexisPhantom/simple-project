//! The resources of one side, each in a state of its own (scripting.md §4.1).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use sixm_resources::ResourceName;
use sixm_security::capability::{CapabilitySet, Side};
use sixm_security::{AuditEmitter, ResourceId};
use sixm_telemetry::Clock;

use crate::budget::TickBudget;
use crate::call::{Caller, Functions, HostResult};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::generated::api::{ClientApi, Log, ServerApi, Timers};
use crate::generated::globals;
use crate::generated::types::LogLevel;
use crate::vm::{Outcome, Vm};

/// One script of a package.
#[derive(Clone, Copy, Debug)]
pub struct Script<'a> {
    /// The file inside the package, such as `server/main.lua`.
    pub file: &'a str,
    /// What is in it.
    pub source: &'a str,
}

/// The scripting host of one side. A server script cannot reach the API of a client, nor the
/// other way round: a host has one of the two.
pub struct LuaHost {
    config: Config,
    clock: Arc<dyn Clock>,
    side: Side,
    functions: Arc<Functions>,
    audit: Arc<Mutex<AuditEmitter>>,
    resources: BTreeMap<ResourceId, Vm>,
    last: u32,
}

impl LuaHost {
    /// The host of a server.
    pub fn server(config: Config, clock: Arc<dyn Clock>, api: Arc<dyn ServerApi>) -> Self {
        Self::new(config, clock, Side::Server, |local| {
            globals::server(&api, local)
        })
    }

    /// The host of a player's game.
    pub fn client(config: Config, clock: Arc<dyn Clock>, api: Arc<dyn ClientApi>) -> Self {
        Self::new(config, clock, Side::Client, |local| {
            globals::client(&api, local)
        })
    }

    fn new(
        config: Config,
        clock: Arc<dyn Clock>,
        side: Side,
        functions: impl FnOnce(&Arc<Local>) -> Functions,
    ) -> Self {
        let local = Local {
            clock: Arc::clone(&clock),
            started_us: clock.monotonic_us().0,
        };
        Self {
            config,
            side,
            functions: Arc::new(functions(&Arc::new(local))),
            audit: Arc::new(Mutex::new(AuditEmitter::new(Arc::clone(&clock)))),
            clock,
            resources: BTreeMap::new(),
            last: 0,
        }
    }

    /// Where its scripts run.
    pub fn side(&self) -> Side {
        self.side
    }

    /// Makes a state for `resource` and runs `scripts` in it, in order. Each has the time a
    /// resource gets in one tick. When one fails, nothing of the resource is left.
    pub fn start(
        &mut self,
        resource: &ResourceName,
        capabilities: CapabilitySet,
        scripts: &[Script<'_>],
    ) -> Result<ResourceId> {
        let id = ResourceId(self.last + 1);
        let side = self.side;
        let vm = Vm::new(resource, side, &self.config, Arc::clone(&self.clock))?;
        let audit = Arc::clone(&self.audit);
        let caller = Caller::new(id, resource.clone(), side, capabilities, audit);
        let installed = self.functions.install(vm.lua(), caller);
        installed.map_err(|source| Error::State {
            resource: resource.clone(),
            source,
        })?;
        for script in scripts {
            // A start is not a tick, so there is always room.
            let mut whole = TickBudget::new(0, self.config.slice(side));
            let ran = vm.run(&mut whole, script.file, script.source);
            let outcome = ran.map_err(Error::Script)?;
            debug_assert_eq!(outcome, Outcome::Finished);
        }
        self.last = id.0;
        self.resources.insert(id, vm);
        Ok(id)
    }

    /// Drops the state of a resource. False when it does not run.
    pub fn stop(&mut self, resource: ResourceId) -> bool {
        self.resources.remove(&resource).is_some()
    }

    /// The state of a resource that runs.
    pub fn vm(&self, resource: ResourceId) -> Option<&Vm> {
        self.resources.get(&resource)
    }
}

/// What the host serves without the program around it.
pub(crate) struct Local {
    clock: Arc<dyn Clock>,
    started_us: i64,
}

impl Log for Local {
    fn write(&self, caller: &Caller, level: LogLevel, message: &str) -> HostResult<()> {
        let resource = caller.resource();
        match level {
            LogLevel::Trace => tracing::trace!(%resource, "{message}"),
            LogLevel::Debug => tracing::debug!(%resource, "{message}"),
            LogLevel::Info => tracing::info!(%resource, "{message}"),
            LogLevel::Warn => tracing::warn!(%resource, "{message}"),
            LogLevel::Error => tracing::error!(%resource, "{message}"),
        }
        Ok(())
    }
}

impl Timers for Local {
    fn now(&self, _: &Caller) -> HostResult<u64> {
        let since = self.clock.monotonic_us().0.saturating_sub(self.started_us);
        Ok(u64::try_from(since).unwrap_or(0) / 1000)
    }
}
