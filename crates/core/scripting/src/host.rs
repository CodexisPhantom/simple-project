//! The resources of one side, each in a state of its own, and their ticks (scripting.md §4.1 and
//! §4.5).

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use mlua::MultiValue;
use sixm_resources::ResourceName;
use sixm_security::capability::{CapabilitySet, Side};
use sixm_security::{AuditEmitter, ResourceId};
use sixm_telemetry::Clock;

use crate::budget::{TickBudget, TickReport};
use crate::call::{Caller, Functions, HostResult};
use crate::config::Config;
use crate::error::{Error, Result, ScriptError};
use crate::events::LocalEvents;
use crate::generated::api::{ClientApi, Log, ServerApi};
use crate::generated::globals;
use crate::generated::types::{LogLevel, Payload, Scalar};
use crate::scheduler::{Entry, Scheduler, Work};
use crate::vm::{Outcome, Vm};

/// Errors of threads that nobody asked for yet. The log has all of them.
const MAX_ERRORS: usize = 64;

/// The events that tell a resource about the others, with the name of the other as `resource`.
const STARTED: &str = "onResourceStart";
const STOPPED: &str = "onResourceStop";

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
    scheduler: Arc<Scheduler>,
    events: Arc<LocalEvents>,
    resources: BTreeMap<ResourceId, Resource>,
    errors: VecDeque<ScriptError>,
    last: u32,
    ticks: u64,
}

/// A resource that runs.
struct Resource {
    vm: Vm,
    caller: Arc<Caller>,
}

impl LuaHost {
    /// The host of a server.
    pub fn server(config: Config, clock: Arc<dyn Clock>, api: Arc<dyn ServerApi>) -> Self {
        let scheduler = Arc::new(Scheduler::new(Arc::clone(&clock)));
        let events = Arc::new(LocalEvents::new(api.clone(), Arc::clone(&scheduler)));
        let functions = globals::server(&api, &events, &Arc::new(HostLog), &scheduler);
        Self::new(config, clock, Side::Server, functions, (scheduler, events))
    }

    /// The host of a player's game.
    pub fn client(config: Config, clock: Arc<dyn Clock>, api: Arc<dyn ClientApi>) -> Self {
        let scheduler = Arc::new(Scheduler::new(Arc::clone(&clock)));
        let events = Arc::new(LocalEvents::new(api.clone(), Arc::clone(&scheduler)));
        let functions = globals::client(&api, &events, &Arc::new(HostLog), &scheduler);
        Self::new(config, clock, Side::Client, functions, (scheduler, events))
    }

    fn new(
        config: Config,
        clock: Arc<dyn Clock>,
        side: Side,
        functions: Functions,
        (scheduler, events): (Arc<Scheduler>, Arc<LocalEvents>),
    ) -> Self {
        Self {
            config,
            side,
            functions: Arc::new(functions),
            audit: Arc::new(Mutex::new(AuditEmitter::new(Arc::clone(&clock)))),
            clock,
            scheduler,
            events,
            resources: BTreeMap::new(),
            errors: VecDeque::new(),
            last: 0,
            ticks: 0,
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
        let caller = Caller::new(id, resource.clone(), side, capabilities, audit, vm.lua());
        let caller = caller.map(Arc::new).and_then(|caller| {
            self.functions.install(vm.lua(), Arc::clone(&caller))?;
            Ok(caller)
        });
        let caller = caller.map_err(|source| Error::State {
            resource: resource.clone(),
            source,
        })?;
        for script in scripts {
            // A start is not a tick, so there is always room.
            let mut whole = TickBudget::new(self.ticks, self.config.slice(side));
            if let Err(error) = vm.run(&mut whole, script.file, script.source) {
                self.scheduler.forget(id);
                self.events.forget(id);
                return Err(Error::Script(error));
            }
        }
        self.last = id.0;
        self.announce(STARTED, resource);
        self.resources.insert(id, Resource { vm, caller });
        Ok(id)
    }

    /// Drops the state of a resource with its threads, timeouts and handlers. False when it does
    /// not run.
    pub fn stop(&mut self, resource: ResourceId) -> bool {
        self.scheduler.forget(resource);
        self.events.forget(resource);
        let Some(stopped) = self.resources.remove(&resource) else {
            return false;
        };
        self.announce(STOPPED, stopped.caller.resource());
        true
    }

    /// Tells the resources that run what another one did.
    fn announce(&mut self, event: &str, resource: &ResourceName) {
        let name = Scalar::Text(resource.to_string());
        let fields = vec![("resource".to_owned(), name)];
        let payload = Payload { fields };
        let told = self.resources.iter().filter_map(|(id, it)| {
            let error = self.events.fire(&it.caller, event, &payload).err()?;
            Some((*id, it.vm.host_error(&error)))
        });
        for (id, error) in told.collect::<Vec<_>>() {
            self.failed(id, error);
        }
    }

    /// How many handlers of events a resource has.
    pub fn event_handlers(&self, resource: ResourceId) -> usize {
        self.events.count(resource)
    }

    /// The state of a resource that runs.
    pub fn vm(&self, resource: ResourceId) -> Option<&Vm> {
        self.resources.get(&resource).map(|it| &it.vm)
    }

    /// One tick of a server, or one frame of a client: what is due goes on, each thread once,
    /// until the time all scripts share is over.
    pub fn tick(&mut self) -> TickReport {
        self.ticks += 1;
        let mut budget = TickBudget::new(self.ticks, self.config.slice(self.side));
        self.scheduler.begin();
        while let Some(entry) = self.scheduler.next() {
            // Asked first, or a timeout would become a thread for nothing.
            if !budget.asks_room() {
                self.scheduler.put_back(entry);
                break;
            }
            let id = entry.resource;
            if let Err(error) = self.go_on(&mut budget, &entry) {
                self.failed(id, *error);
            }
        }
        self.scheduler.end();
        budget.finish()
    }

    /// Lets what is due go on until it waits or ends.
    fn go_on(
        &self,
        budget: &mut TickBudget,
        entry: &Entry,
    ) -> std::result::Result<(), Box<ScriptError>> {
        let Some(Resource { vm, caller }) = self.resources.get(&entry.resource) else {
            return Ok(());
        };
        let mut arguments = MultiValue::new();
        let thread = match &entry.work {
            Work::Thread(thread) => Ok(thread.clone()),
            Work::Timeout(handler) => caller.thread(*handler),
            Work::Event(function, payload) => {
                arguments.push_back(payload.clone());
                caller.thread_of(function)
            }
        };
        let thread = thread.map_err(|error| Box::new(vm.host_error(&error)))?;
        self.scheduler.enter(&thread);
        let ran = vm.resume(budget, &thread, arguments);
        let yielded = matches!(ran, Ok(Outcome::Yielded));
        self.scheduler.leave(entry, yielded);
        ran.map(|_| ())
    }

    /// Reports the error of a thread, which is over, and stops a resource that does not learn.
    fn failed(&mut self, id: ResourceId, error: ScriptError) {
        let resource = &error.resource;
        tracing::error!(%resource, trace = error.trace, "{error}");
        if self.vm(id).is_some_and(Vm::is_hopeless) {
            tracing::error!(%resource, "stopped, since it went over its limits again and again");
            self.stop(id);
        }
        if self.errors.len() == MAX_ERRORS {
            self.errors.pop_front();
        }
        self.errors.push_back(error);
    }

    /// The latest errors of threads since the last call, oldest first.
    pub fn take_errors(&mut self) -> Vec<ScriptError> {
        self.errors.drain(..).collect()
    }
}

/// The log of a script, which is the one of the program.
pub(crate) struct HostLog;

impl Log for HostLog {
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
