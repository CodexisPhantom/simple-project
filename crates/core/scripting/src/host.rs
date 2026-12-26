//! The resources of one side, each in a state of its own, and their ticks (scripting.md §4.1 and
//! §4.5).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mlua::MultiValue;
use sixm_common::{EntityId, SessionId};
use sixm_proto::{BagScope, BagValue, ControlMessage};
use sixm_resources::{Manifest, ResourceName, ResourcePackage};
use sixm_security::capability::{CapabilitySet, Side};
use sixm_security::{AuditEmitter, EventId, ResourceId};
use sixm_telemetry::Clock;

use crate::budget::{TickBudget, TickReport};
use crate::call::{Caller, Declared, Functions, HostResult};
use crate::calls::Calls;
use crate::command::{CommandInfo, LocalCommands};
use crate::config::Config;
use crate::diagnostics::ErrorLog;
use crate::error::{Error, Result, ScriptError};
use crate::events::LocalEvents;
use crate::export::LocalExports;
use crate::generated::api::{ClientApi, Log, Players, ServerApi};
use crate::generated::globals;
use crate::generated::types::{ErrorKind, HostError, LogLevel, Payload, PlayerId, Scalar};
use crate::net::{NetEvents, Outgoing, Passed, Received};
use crate::profiler::{Profiler, ResourceProfile};
use crate::resources::{LocalResources, Order};
use crate::running::{Resource, Running};
use crate::scheduler::Arguments;
use crate::scheduler::{Entry, Scheduler, Work};
use crate::state_bag::{LocalBags, Refusal};
use crate::vm::{Code, Outcome, Vm};

/// Ticks between two looks for buckets of clients that sent nothing for a while.
const SWEEP_EVERY: u64 = 1024;

/// The least time between two lines about what a resource had no room for.
const TELL_DROPS_EVERY_US: i64 = 10_000_000;

/// Why [`LuaHost::go_on`] ran nothing to its next stop.
pub(crate) enum Stopped {
    /// The error ended the thread.
    Failed(Box<ScriptError>),
    /// The resource has too many coroutines alive for another one.
    NoRoom(Box<ScriptError>),
}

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

/// The interfaces the host serves itself.
pub(crate) struct Served {
    pub(crate) commands: Arc<LocalCommands>,
    pub(crate) events: Arc<LocalEvents>,
    pub(crate) exports: Arc<LocalExports>,
    pub(crate) log: Arc<HostLog>,
    pub(crate) resources: Arc<LocalResources>,
    pub(crate) state_bags: Arc<LocalBags>,
    pub(crate) timers: Arc<Scheduler>,
}

/// What the host asks the program around it for that.
struct Program {
    players: Arc<dyn Players>,
}

/// The scripting host of one side. A server script cannot reach the API of a client, nor the
/// other way round: a host has one of the two.
pub struct LuaHost {
    config: Config,
    clock: Arc<dyn Clock>,
    side: Side,
    functions: Arc<Functions>,
    pub(crate) served: Served,
    audit: Arc<Mutex<AuditEmitter>>,
    running: Arc<Running>,
    errors: ErrorLog,
    profiler: Profiler,
    pub(crate) calls: Calls,
    /// Those the host stopped, and why, until the lifecycle asks.
    pub(crate) ended: Vec<(ResourceId, String)>,
    /// Handlers and timeouts that were not run for want of room, since the last line about them.
    dropped: BTreeMap<ResourceId, usize>,
    told_drops_us: Option<i64>,
    /// Whether the states held more than planned when last looked at.
    is_over_memory: bool,
    last: u32,
}

impl LuaHost {
    /// The host of a server.
    pub fn server(config: Config, clock: Arc<dyn Clock>, api: Arc<dyn ServerApi>) -> Self {
        let program = Program {
            players: api.clone(),
        };
        let functions = |served: &Served| globals::server(&api, served);
        Self::new(config, clock, Side::Server, program, functions)
    }

    /// The host of a player's game.
    pub fn client(config: Config, clock: Arc<dyn Clock>, api: Arc<dyn ClientApi>) -> Self {
        let program = Program {
            players: api.clone(),
        };
        let functions = |served: &Served| globals::client(&api, served);
        Self::new(config, clock, Side::Client, program, functions)
    }

    fn new(
        config: Config,
        clock: Arc<dyn Clock>,
        side: Side,
        program: Program,
        functions: impl FnOnce(&Served) -> Functions,
    ) -> Self {
        let running = Arc::new(Running::default());
        let timers = Arc::new(Scheduler::new(Arc::clone(&clock)));
        let queue = || Arc::clone(&timers);
        let max_depth = config.max_export_depth;
        let resources = Arc::new(LocalResources::new(side, &running));
        let net = NetEvents::new(side, Arc::clone(&clock));
        let served = Served {
            commands: Arc::new(LocalCommands::new(&running, queue(), program.players)),
            events: Arc::new(LocalEvents::new(net, queue())),
            exports: Arc::new(LocalExports::new(&running, resources.clone(), max_depth)),
            log: Arc::new(HostLog),
            resources,
            state_bags: Arc::new(LocalBags::new(side)),
            timers,
        };
        Self {
            config,
            side,
            functions: Arc::new(functions(&served)),
            served,
            audit: Arc::new(Mutex::new(AuditEmitter::new(Arc::clone(&clock)))),
            clock,
            running,
            errors: ErrorLog::default(),
            profiler: Profiler::default(),
            calls: Calls::default(),
            ended: Vec::new(),
            dropped: BTreeMap::new(),
            told_drops_us: None,
            is_over_memory: false,
            last: 0,
        }
    }

    /// CPU time all scripts together may use in a tick.
    pub(crate) fn slice(&self) -> Duration {
        self.config.slice(self.side)
    }

    /// Where its scripts run.
    pub fn side(&self) -> Side {
        self.side
    }

    /// Makes a state for the resource of `manifest` and runs `scripts` in it, in order. Each has the
    /// time all resources share in one tick. When one fails, nothing of the resource is left.
    pub fn start(
        &mut self,
        manifest: &Manifest,
        capabilities: CapabilitySet,
        scripts: &[Script<'_>],
    ) -> Result<ResourceId> {
        let scripts: Vec<_> = scripts
            .iter()
            .map(|script| (script.file, Code::Text(script.source)))
            .collect();
        self.start_from(manifest, capabilities, &scripts, None)
    }

    /// The same, and the scripts can read the files of `package`.
    pub(crate) fn start_from(
        &mut self,
        manifest: &Manifest,
        capabilities: CapabilitySet,
        scripts: &[(&str, Code<'_>)],
        package: Option<Arc<ResourcePackage>>,
    ) -> Result<ResourceId> {
        let id = ResourceId(self.last + 1);
        let resource = &manifest.name;
        let declared = Declared::of(manifest, self.side)?;
        let config = self.config.with(&manifest.limits, self.side);
        let vm = Vm::new(resource, self.side, &config, Arc::clone(&self.clock))?;
        let audit = Arc::clone(&self.audit);
        let caller = Caller::new(id, manifest, declared, capabilities, audit, &vm);
        let caller = caller.map(|caller| caller.reading(package));
        let caller = caller.map(Arc::new).and_then(|caller| {
            self.functions.install(vm.lua(), Arc::clone(&caller))?;
            Ok(caller)
        });
        let caller = caller.map_err(|source| Error::State {
            resource: resource.clone(),
            source,
        })?;
        self.served.events.net().add(id, manifest)?;
        for &(file, code) in scripts {
            // A start is not a tick, so there is always room.
            let mut whole = TickBudget::new(self.running.tick(), self.config.slice(self.side));
            let ran = vm.start(&mut whole, file, code);
            self.take_faults();
            if let Err(error) = ran {
                self.forget(id);
                self.note((*error).clone());
                return Err(Error::Script(error));
            }
        }
        if let Some(event) = self.served.events.unregistered(id) {
            self.forget(id);
            let resource = resource.clone();
            return Err(Error::Unregistered { resource, event });
        }
        // A fifth of what an idle state holds is what its start left behind, and it makes no garbage
        // that would let the collector find that. It cannot fail: Luau has no finalizers.
        let _ = vm.lua().gc_collect();
        // What a start took is not what a tick costs.
        vm.meter().counts().take_cpu();
        self.last = id.0;
        self.announce(STARTED, resource);
        let vm = Arc::new(vm);
        self.running.add(Resource { vm, caller });
        self.tell_memory();
        Ok(id)
    }

    /// Reads scripts without running them. The error is that of the first one that makes no sense.
    pub(crate) fn compile<'a>(
        &mut self,
        manifest: &Manifest,
        scripts: impl IntoIterator<Item = Script<'a>>,
    ) -> Result<()> {
        let config = self.config.with(&manifest.limits, self.side);
        let clock = Arc::clone(&self.clock);
        let vm = Vm::new(&manifest.name, self.side, &config, clock)?;
        for script in scripts {
            if let Err(error) = vm.compile(script.file, script.source) {
                self.note((*error).clone());
                return Err(Error::Script(error));
            }
        }
        Ok(())
    }

    pub(crate) fn running(&self) -> &Running {
        &self.running
    }

    /// Drops what the host keeps for a resource.
    fn forget(&mut self, id: ResourceId) {
        self.served.timers.forget(id);
        self.served.events.forget(id);
        self.served.commands.forget(id);
        self.served.state_bags.forget(id);
        self.calls.forget(id);
        self.dropped.remove(&id);
    }

    /// Drops the state of a resource with its threads, timeouts and handlers. False when it does
    /// not run.
    pub fn stop(&mut self, resource: ResourceId) -> bool {
        self.tell_drops();
        self.forget(resource);
        let Some(stopped) = self.running.remove(resource) else {
            return false;
        };
        self.profiler.forget(resource);
        self.announce(STOPPED, stopped.caller.resource());
        true
    }

    /// Tells the resources that run what another one did.
    fn announce(&mut self, event: &str, resource: &ResourceName) {
        let name = Scalar::Text(resource.to_string());
        let fields = vec![("resource".into(), name)];
        let payload = Payload { fields };
        for Resource { vm, caller } in self.running.all() {
            if let Err(error) = self.served.events.fire(&caller, event, &payload, None) {
                self.failed(caller.id(), vm.host_error(&error));
            }
        }
    }

    /// Runs a line of the console, or of a player's chat, as the command it names.
    pub fn run_command(&self, source: Option<PlayerId>, line: &str) -> HostResult<()> {
        self.served.commands.run(None, source, line)
    }

    /// The commands of all resources, by name.
    pub fn commands(&self) -> Vec<CommandInfo> {
        self.served.commands.all()
    }

    /// How many commands of players were refused since the last time, because the player may not run
    /// them.
    pub fn take_refused_commands(&self) -> u32 {
        self.served.commands.take_refused()
    }

    /// A client is there, in routing bucket 0. It is told which resources have net events, and gets
    /// those for all and the state it sees.
    pub fn join(&mut self, client: SessionId) {
        self.served.events.net().join(client);
        self.served.state_bags.join(client);
    }

    /// A client is in another routing bucket, where it sees the state of other players.
    pub fn set_bucket(&mut self, client: SessionId, bucket: u16) {
        self.served.state_bags.set_bucket(client, bucket);
    }

    /// A client was told of an entity, or that it is out of its sight. It gets the state of those it
    /// knows.
    pub fn show(&mut self, client: SessionId, entity: EntityId, is_shown: bool) {
        self.served.state_bags.show(client, entity, is_shown);
    }

    /// Drops the state of entities that are gone.
    pub fn sweep_state(&mut self, is_live: impl Fn(EntityId) -> bool) {
        self.served.state_bags.sweep(is_live);
    }

    /// A client is gone.
    pub fn leave(&mut self, client: SessionId) {
        self.served.events.net().leave(client);
        self.served.state_bags.leave(client);
    }

    /// Checks one key of state that a client wrote, and takes it. `simulates` says whether the
    /// client simulates the entity it is about.
    pub fn receive_state(
        &mut self,
        client: SessionId,
        bag: BagScope,
        key: &str,
        value: Option<BagValue>,
        simulates: bool,
    ) -> Received {
        let net = self.served.events.net();
        if let Err(received) = net.admit(client) {
            return received;
        }
        let bags = &self.served.state_bags;
        let may_send_on = |bytes| net.may_send_on(client, bytes);
        match bags.receive(client, bag, key, value, simulates, may_send_on) {
            Ok(()) => Received::Delivered,
            Err(Refusal::Declined) => Received::Declined,
            Err(Refusal::Malformed) => net.malformed(client),
        }
    }

    /// Checks a net event of a client and starts its handlers, which run in the next tick.
    pub fn receive(
        &mut self,
        client: SessionId,
        resource: ResourceId,
        event: EventId,
        payload: &[u8],
    ) -> Received {
        let net = self.served.events.net();
        match net.receive(client, resource, event, payload) {
            Ok(passed) => self.deliver(&passed, Some(PlayerId(client.0))),
            Err(received) => received,
        }
    }

    /// Tells a client host what the server said: which resources it runs, an event or state. It
    /// ignores what is not for scripts.
    pub fn hear(&mut self, message: &ControlMessage) {
        self.served.state_bags.hear(message);
        if let Some(passed) = self.served.events.net().hear(message) {
            self.deliver(&passed, None);
        }
    }

    pub(crate) fn deliver(&mut self, passed: &Passed, source: Option<PlayerId>) -> Received {
        let Some(Resource { vm, caller }) = self.running.get(passed.resource) else {
            return Received::Dropped;
        };
        let events = Arc::clone(&self.served.events);
        // Before the payload goes into the state: what is not queued costs next to nothing.
        if let Some(runs) = events.no_room_for(&caller, &passed.event) {
            self.drop_runs(passed.resource, runs);
            return Received::Dropped;
        }
        let fired = events.fire(&caller, &passed.event, &passed.payload, source);
        if let Err(error) = fired {
            self.failed(caller.id(), vm.host_error(&error));
            return Received::Dropped;
        }
        Received::Delivered
    }

    /// What the other side has to know since the last time: the state that changed, each key once,
    /// then what scripts sent and which resources run, in order.
    pub fn take_outgoing(&mut self) -> Vec<Outgoing> {
        let net = self.served.events.net();
        let mut out = Vec::new();
        let bags = &self.served.state_bags;
        bags.take_outgoing(&mut out, || net.may_send_to_server());
        net.take_outgoing(&mut out);
        out
    }

    /// How many handlers of events a resource has.
    pub fn event_handlers(&self, resource: ResourceId) -> usize {
        self.served.events.count(resource)
    }

    /// The state of a resource that runs.
    pub fn vm(&self, resource: ResourceId) -> Option<Arc<Vm>> {
        self.running.get(resource).map(|it| it.vm)
    }

    /// One tick of a server, or one frame of a client: what is due goes on, each thread once,
    /// until the time all scripts share is over.
    pub fn tick(&mut self) -> TickReport {
        let number = self.running.next_tick();
        let mut budget = TickBudget::new(number, self.config.slice(self.side));
        let scheduler = Arc::clone(&self.served.timers);
        let now = scheduler.begin();
        while let Some(mut entry) = scheduler.next() {
            // Asked first, or a timeout would become a thread for nothing.
            if !budget.asks_room() {
                scheduler.put_back(entry);
                break;
            }
            self.run_entry(&mut budget, &mut entry);
        }
        scheduler.end();
        let is_due = |last| now.0 - last >= TELL_DROPS_EVERY_US;
        if !self.dropped.is_empty() && self.told_drops_us.is_none_or(is_due) {
            self.tell_drops();
        }
        if number.is_multiple_of(SWEEP_EVERY) {
            self.served.events.net().sweep();
            self.tell_memory();
        }
        self.profiler.sample(&self.running, now);
        budget.finish()
    }

    /// Lets what is due go on until it waits or ends.
    pub(crate) fn go_on(
        &self,
        budget: &mut TickBudget,
        entry: &mut Entry,
    ) -> std::result::Result<(Outcome, MultiValue), Stopped> {
        let Some(Resource { vm, caller }) = self.running.get(entry.resource) else {
            return Ok((Outcome::Finished, MultiValue::new()));
        };
        let mut arguments = Arguments::Nothing;
        let scheduler = &self.served.timers;
        vm.threads().at_tick(budget.number());
        // Raising that error in the state and reading it back would be most of what a dropped run
        // costs, so it is not tried.
        if matches!(entry.work, Work::Handler(..)) && vm.threads().found_no_room() {
            let why = "too many coroutines are alive";
            let error = HostError::new(ErrorKind::BudgetExceeded, why);
            return Err(Stopped::NoRoom(Box::new(vm.host_error(&error))));
        }
        let thread = match &mut entry.work {
            Work::Thread(thread) => Ok(thread.clone()),
            Work::Timeout(handler) => caller.thread(*handler),
            Work::Handler(function, values) => {
                arguments = std::mem::take(values);
                caller.thread_of(function)
            }
        };
        // At its limit, making one looks at all of them: that is time of this resource.
        let looked = vm.threads().take_unpaid_us();
        if looked > 0 {
            vm.meter().counts().spent(looked);
            budget.spend(Duration::from_micros(looked));
        }
        let thread = thread.map_err(|error| {
            let error = Box::new(vm.host_error(&error));
            if vm.threads().is_full() {
                Stopped::NoRoom(error)
            } else {
                Stopped::Failed(error)
            }
        })?;
        scheduler.enter(entry, &thread);
        let ran = vm.resume(budget, &thread, arguments, &entry.origin);
        let yielded = matches!(ran, Ok((Outcome::Yielded, _)));
        scheduler.leave(entry, yielded);
        ran.map_err(Stopped::Failed)
    }

    /// Warns, once each time, when the states of all resources hold more together than planned.
    /// Nothing is refused: what runs is for the operator to decide.
    fn tell_memory(&mut self) {
        let resources = self.running.all();
        let used: usize = resources.iter().map(|it| it.vm.used_memory()).sum();
        let used = u64::try_from(used).unwrap_or(u64::MAX);
        let planned = self.config.planned_memory(self.side);
        let is_over = used > planned;
        if is_over && !self.is_over_memory {
            tracing::warn!(
                "the scripts of {} resources hold {} MiB together, more than the {} MiB that \
                 are planned for",
                resources.len(),
                used >> 20,
                planned >> 20
            );
        }
        self.is_over_memory = is_over;
    }

    /// Counts `runs` of handlers or timeouts of a resource that had no room.
    pub(crate) fn drop_runs(&mut self, id: ResourceId, runs: usize) {
        *self.dropped.entry(id).or_default() += runs;
    }

    /// One line and one error for each resource, with the number of what was not run.
    fn tell_drops(&mut self) {
        for (id, runs) in std::mem::take(&mut self.dropped) {
            let Some(vm) = self.vm(id) else {
                continue;
            };
            let (threads, pending) = (vm.max_threads(), vm.max_pending());
            let why = format!(
                "{runs} runs of handlers and timeouts were dropped: the resource may have \
                 {threads} coroutines alive and {pending} handlers waiting (on a server: \
                 [resources] max_threads in server.toml)"
            );
            let error = vm.host_error(&HostError::new(ErrorKind::BudgetExceeded, why));
            self.note(error);
            self.told_drops_us = Some(self.clock.monotonic_us().0);
        }
    }

    /// Reports what went wrong in exports since the last time.
    pub(crate) fn take_faults(&mut self) {
        for (id, error) in self.running.take_faults() {
            self.failed(id, error);
        }
    }

    /// Reports the error of a thread, which is over, and stops a resource that does not learn.
    pub(crate) fn failed(&mut self, id: ResourceId, error: ScriptError) {
        let (resource, why) = (error.resource.clone(), error.to_string());
        if let Some(vm) = self.vm(id) {
            vm.meter().counts().errors.add();
        }
        self.note(error);
        if self.vm(id).is_some_and(|vm| vm.is_hopeless()) {
            tracing::error!(%resource, "stopped, since it went over its limits again and again");
            self.stop(id);
            let why = format!("it went over its limits again and again: {why}");
            self.ended.push((id, why));
        }
    }

    /// Shows an error to the operator, and keeps it for whoever asks later.
    fn note(&mut self, error: ScriptError) {
        tracing::error!("{}", error.report());
        self.errors.note(error);
    }

    /// What each resource that runs costs, in the order they started.
    pub fn profile(&self) -> Vec<ResourceProfile> {
        let now = self.clock.monotonic_us();
        let mut profiles = Vec::new();
        self.running.each(|id, resource| {
            let threads = self.served.timers.waiting(id);
            profiles.push(self.profiler.profile(id, resource, now, threads));
        });
        profiles
    }

    /// What scripts want done to resources, in order. The program does it, or not.
    pub fn take_orders(&mut self) -> Vec<Order> {
        self.served.resources.take_orders()
    }

    /// The latest 16 errors of each resource, oldest first. A resource that has stopped keeps its
    /// own.
    pub fn errors(&self) -> Vec<&ScriptError> {
        self.errors.all()
    }

    /// The same, and forgets them.
    pub fn take_errors(&mut self) -> Vec<ScriptError> {
        let errors = std::mem::take(&mut self.errors);
        errors.all().into_iter().cloned().collect()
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
