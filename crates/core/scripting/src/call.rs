//! One call from a script into the host: who calls, what it may do, and how it is answered.
//!
//! The generated functions are a check, the arguments and the call. What those three words mean
//! is here (scripting.md §3.2 and §5).

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use mlua::chunk::{ChunkMode, Compiler};
use mlua::{Function, Lua, MultiValue, Thread, Value};
use sixm_resources::manifest::ExportDecl;
use sixm_resources::{Manifest, ResourceName, ResourcePackage};
use sixm_security::capability::{Capability, CapabilitySet, Side};
use sixm_security::{AuditEmitter, AuditKind, AuditRecord, AuditSubject, ResourceId};

use crate::budget::Meter;
use crate::command::Command;
use crate::convert::{self, FromScript, IntoScript};
use crate::diagnostics::Origin;
use crate::export::Export;
use crate::generated::types::{ErrorKind, HandlerId, HostError};
use crate::handlers::Handlers;
use crate::page::Page;
use crate::vm::Vm;

/// Makes the functions of the host globals. Compiled once: that takes as long as running it.
static GLUE: LazyLock<mlua::Result<Vec<u8>>> =
    LazyLock::new(|| Compiler::new().compile(include_str!("glue.lua")));

/// What a function of the host answers.
pub type HostResult<T> = Result<T, HostError>;

impl HostError {
    /// An error a script can catch.
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        let message = message.into();
        Self { kind, message }
    }
}

/// `kind: message`, which is what the script gets.
impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.kind.as_str(), self.message)
    }
}

impl std::error::Error for HostError {}

/// The answer of a function nobody serves on this host.
pub(crate) fn missing<T>(function: &str) -> HostResult<T> {
    let message = format!("this host does not serve `{function}`");
    Err(HostError::new(ErrorKind::NotFound, message))
}

/// Too many coroutines, or no memory for what the host wants to make in a state.
pub(crate) fn too_much(error: mlua::Error) -> HostError {
    let why = error.to_string();
    let why = why.trim_start_matches("runtime error: ");
    HostError::new(ErrorKind::BudgetExceeded, why)
}

/// The resource a call comes from.
pub struct Caller {
    id: ResourceId,
    resource: ResourceName,
    /// Where its files are.
    package: Option<Arc<ResourcePackage>>,
    side: Side,
    capabilities: CapabilitySet,
    audit: Arc<Mutex<AuditEmitter>>,
    declared: Declared,
    meter: Arc<Meter>,
    handlers: Handlers,
    /// Handlers of it that may wait for their turn.
    max_pending: usize,
    /// How many of its exports run now, one inside the other.
    answering: AtomicU8,
}

/// What the manifest of a resource offers on one side.
#[derive(Debug)]
pub(crate) struct Declared {
    pub(crate) exports: Vec<Export>,
    pub(crate) commands: Vec<Command>,
    pub(crate) page: Option<Page>,
}

impl Declared {
    pub(crate) fn of(manifest: &Manifest, side: Side) -> crate::error::Result<Self> {
        let is_here = |export: &&ExportDecl| match export.side {
            sixm_resources::manifest::Side::Server => side == Side::Server,
            sixm_resources::manifest::Side::Client => side == Side::Client,
        };
        let exports = manifest.exports.iter().filter(is_here);
        let commands = manifest.commands.iter();
        Ok(Self {
            exports: exports.map(Export::declare).collect::<Result<_, _>>()?,
            commands: commands.map(Command::declare).collect::<Result<_, _>>()?,
            page: Page::declare(manifest)?,
        })
    }
}

impl Caller {
    pub(crate) fn new(
        id: ResourceId,
        manifest: &Manifest,
        declared: Declared,
        capabilities: CapabilitySet,
        audit: Arc<Mutex<AuditEmitter>>,
        vm: &Vm,
    ) -> mlua::Result<Self> {
        Ok(Self {
            id,
            resource: manifest.name.clone(),
            package: None,
            side: vm.side(),
            capabilities,
            audit,
            declared,
            meter: Arc::clone(vm.meter()),
            handlers: Handlers::new(vm.lua())?,
            max_pending: vm.max_pending(),
            answering: AtomicU8::new(0),
        })
    }

    /// Handlers of it that may wait for their turn.
    pub(crate) fn max_pending(&self) -> usize {
        self.max_pending
    }

    /// Gives it the files of a package.
    pub(crate) fn reading(self, package: Option<Arc<ResourcePackage>>) -> Self {
        Self { package, ..self }
    }

    pub(crate) fn package(&self) -> Option<&ResourcePackage> {
        self.package.as_deref()
    }

    pub(crate) fn declared(&self) -> &Declared {
        &self.declared
    }

    pub(crate) fn meter(&self) -> &Meter {
        &self.meter
    }

    pub(crate) fn answering(&self) -> &AtomicU8 {
        &self.answering
    }

    /// Whether one of its exports runs.
    pub(crate) fn is_answering(&self) -> bool {
        self.answering.load(Ordering::Relaxed) > 0
    }

    /// Its handle for as long as it runs.
    pub fn id(&self) -> ResourceId {
        self.id
    }

    /// Its name.
    pub fn resource(&self) -> &ResourceName {
        &self.resource
    }

    /// Where it runs.
    pub fn side(&self) -> Side {
        self.side
    }

    /// What it was granted, for the grants no single function stands for, such as `command.kick`.
    pub fn capabilities(&self) -> &CapabilitySet {
        &self.capabilities
    }

    pub(crate) fn handlers(&self) -> &Handlers {
        &self.handlers
    }

    /// Makes a coroutine of a function the script gave. The number is no longer good after that.
    pub(crate) fn thread(&self, handler: HandlerId) -> HostResult<Thread> {
        let function = self.handlers.get(handler).map_err(too_much)?;
        self.release(handler);
        let function = function.ok_or_else(|| {
            let why = format!("there is no handler {}", handler.0);
            HostError::new(ErrorKind::InvalidArgument, why)
        })?;
        self.thread_of(&function)
    }

    /// Makes a coroutine of a function of this state.
    pub(crate) fn thread_of(&self, function: &Function) -> HostResult<Thread> {
        let lua = self.handlers.lua().ok_or_else(|| {
            let why = "the resource has stopped";
            HostError::new(ErrorKind::NotFound, why)
        })?;
        lua.create_thread(function.clone()).map_err(too_much)
    }

    /// Where a coroutine comes from that the script makes now, in one that came from `maker`.
    pub(crate) fn origin(&self, body: &'static str, maker: &Origin) -> Origin {
        match self.handlers.lua() {
            Some(lua) => Origin::made(body, &lua, &self.resource, maker),
            None => maker.clone(),
        }
    }

    /// Forgets a function the script gave.
    pub fn release(&self, handler: HandlerId) {
        // It cannot fail: taking something out of a table needs no memory.
        let _ = self.handlers.remove(handler);
    }

    /// Whether `thread`, which has to be of this state, is the coroutine that calls.
    pub(crate) fn runs(&self, thread: &Thread) -> bool {
        let lua = self.handlers.lua();
        lua.is_some_and(|lua| lua.current_thread() == *thread)
    }

    fn needs(&self, capability: Capability) -> HostResult<()> {
        if self.capabilities.grants(capability) {
            return Ok(());
        }
        Err(self.denied(capability.as_str()))
    }

    /// Records that a grant is missing, and says so.
    pub(crate) fn denied(&self, grant: &str) -> HostError {
        let name = self.resource.as_str();
        let subject = AuditSubject::Resource(self.id);
        let kind = AuditKind::CapabilityDenied;
        let record = AuditRecord::new(kind, subject, Some(name), grant);
        // A script that tries in a loop makes one record.
        let mut audit = self.audit.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(record) = audit.emit(record) {
            tracing::warn!(
                target: "audit",
                kind = ?record.kind,
                resource = name,
                capability = record.detail,
                count = record.count,
                "a call was denied"
            );
        }
        let message = format!("`{grant}` is not granted to `{name}`");
        HostError::new(ErrorKind::CapabilityDenied, message)
    }
}

/// Why a call has no answer.
#[derive(Debug)]
pub(crate) enum Fault {
    /// An argument that does not fit, and which part of it.
    Argument { path: String, why: String },
    /// What the host said.
    Host(HostError),
    /// Lua itself failed, which no script catches when it is out of memory.
    Lua(mlua::Error),
}

impl Fault {
    pub(crate) fn argument(why: impl Into<String>) -> Self {
        let (path, why) = (String::new(), why.into());
        Self::Argument { path, why }
    }

    /// Adds where the value was that did not fit: `request`, then `at`, then `x`.
    pub(crate) fn at(self, place: &str) -> Self {
        match self {
            Self::Argument { path, why } => {
                let is_inner = !path.is_empty() && !path.starts_with('[');
                let dot = if is_inner { "." } else { "" };
                let path = format!("{place}{dot}{path}");
                Self::Argument { path, why }
            }
            other => other,
        }
    }
}

impl From<Fault> for HostError {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Argument { path, why } => {
                Self::new(ErrorKind::InvalidArgument, format!("{path}: {why}"))
            }
            Fault::Host(error) => error,
            Fault::Lua(error) => too_much(error),
        }
    }
}

impl From<HostError> for Fault {
    fn from(error: HostError) -> Self {
        Self::Host(error)
    }
}

impl From<mlua::Error> for Fault {
    fn from(error: mlua::Error) -> Self {
        Self::Lua(error)
    }
}

/// What a generated function comes back with.
pub(crate) type Answer = Result<Value, Fault>;

/// A generated function with the API it calls.
type Run = Box<dyn Fn(&mut Call<'_>) -> Answer + Send + Sync>;

/// Every function of one side. All states of a host share them, so that a new state is cheap.
#[derive(Default)]
pub(crate) struct Functions {
    names: Vec<&'static str>,
    run: Vec<Run>,
}

impl Functions {
    /// Adds a function that answers with `run`. One of the same name goes.
    pub(crate) fn add<A: ?Sized + Send + Sync + 'static>(
        &mut self,
        name: &'static str,
        api: &Arc<A>,
        run: fn(&A, &mut Call<'_>) -> Answer,
    ) {
        let api = Arc::clone(api);
        let run: Run = Box::new(move |call| run(&api, call));
        match self.names.iter().position(|it| *it == name) {
            Some(index) => self.run[index] = run,
            None => {
                self.names.push(name);
                self.run.push(run);
            }
        }
    }

    /// Makes them globals of a state that belongs to `caller`.
    pub(crate) fn install(self: &Arc<Self>, lua: &Lua, caller: Arc<Caller>) -> mlua::Result<()> {
        let functions = Arc::clone(self);
        let is_client = caller.side == Side::Client;
        let names = lua.create_sequence_from(self.names.iter().copied())?;
        // One function for all of them: making one per name is most of the time of a new state.
        let call = lua.create_function(move |lua, mut arguments: MultiValue| {
            let index = arguments.pop_front().and_then(|it| it.as_usize());
            let run = index.and_then(|it| functions.run.get(it.checked_sub(1)?));
            let run = run.ok_or_else(|| mlua::Error::runtime("no such function"))?;
            let taken = 0;
            let mut call = Call {
                lua,
                caller: &caller,
                arguments,
                taken,
            };
            let error = match run(&mut call) {
                Ok(answer) => return Ok((true, answer)),
                Err(Fault::Lua(error)) => return Err(error),
                Err(fault) => HostError::from(fault),
            };
            let text = lua.create_string(error.to_string())?;
            Ok((false, Value::String(text)))
        })?;
        let glue = GLUE.as_ref().map_err(Clone::clone)?;
        let glue = lua.load(glue.as_slice()).set_mode(ChunkMode::Binary);
        glue.set_name("=[sixm]").call((names, call, is_client))
    }
}

/// A call that runs.
pub(crate) struct Call<'a> {
    lua: &'a Lua,
    caller: &'a Caller,
    arguments: MultiValue,
    taken: usize,
}

impl<'a> Call<'a> {
    /// The check. It comes before anything of the script is read.
    pub(crate) fn needs(&self, capability: Capability) -> Result<(), Fault> {
        Ok(self.caller.needs(capability)?)
    }

    /// The next argument.
    pub(crate) fn argument<T: FromScript>(&mut self, name: &str) -> Result<T, Fault> {
        let value = self.arguments.pop_front().unwrap_or(Value::Nil);
        self.taken += 1;
        T::from_script(value, self.caller).map_err(|fault| fault.at(name))
    }

    /// Who calls, once every argument is read. What is left would be ignored without a word, such
    /// as the arguments a script for FiveM puts after the name of an event.
    pub(crate) fn caller(&self) -> Result<&'a Caller, Fault> {
        if let Some(index) = self.arguments.iter().position(|it| !it.is_nil()) {
            let (most, given) = (self.taken, self.taken + index + 1);
            let kind = convert::kind(&self.arguments[index]);
            let why = format!("takes at most {most} arguments, got {kind} as number {given}");
            return Err(HostError::new(ErrorKind::InvalidArgument, why).into());
        }
        Ok(self.caller)
    }

    /// Answers with a value.
    pub(crate) fn reply(&self, answer: impl IntoScript) -> Answer {
        Ok(answer.into_script(self.lua)?)
    }

    /// Answers with nothing.
    pub(crate) fn done(&self) -> Answer {
        Ok(Value::Nil)
    }
}
