//! What a script knows of the resources of its side, and the files and the orders it may ask for
//! (scripting.md §9). [`LuaHost`] is what a [`Lifecycle`](sixm_resources::Lifecycle) runs.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use mlua::chunk::Compiler;
use sixm_resources::config::server_toml::Action;
use sixm_resources::{Backend, Finding, Level, ResourceName, ResourcePackage};
use sixm_security::ResourceId;
use sixm_security::capability::{CapabilitySet, Side};
use sixm_telemetry::SystemClock;

use crate::call::{Caller, HostResult, missing};
use crate::config::Config;
use crate::convert::Bytes;
use crate::error::Result;
use crate::generated::api::Resources;
use crate::generated::types::{ErrorKind, HostError, ResourceState};
use crate::host::{LuaHost, Script};
use crate::running::Running;
use crate::vm::{Code, Vm};

/// Orders that may wait for the end of a tick. A script that gives more is wrong.
const MAX_ORDERS: usize = 64;

/// What a script wants done to a resource. It is done after the tick: a resource cannot be taken
/// down while it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Order {
    /// The resource the script is of.
    pub by: ResourceName,
    /// What to do.
    pub action: Action,
    /// The resource to do it to.
    pub resource: ResourceName,
}

pub(crate) struct LocalResources {
    side: Side,
    running: Weak<Running>,
    /// What the lifecycle said. Empty in a host without one.
    states: Mutex<BTreeMap<String, ResourceState>>,
    orders: Mutex<Vec<Order>>,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl LocalResources {
    pub(crate) fn new(side: Side, running: &Arc<Running>) -> Self {
        Self {
            side,
            running: Arc::downgrade(running),
            states: Mutex::default(),
            orders: Mutex::default(),
        }
    }

    pub(crate) fn take_orders(&self) -> Vec<Order> {
        std::mem::take(&mut lock(&self.orders))
    }

    fn state(&self, name: &str) -> ResourceState {
        if let Some(&state) = lock(&self.states).get(name) {
            return state;
        }
        let running = self.running.upgrade();
        match running.and_then(|running| running.named(name)) {
            Some(_) => ResourceState::Started,
            None => ResourceState::Absent,
        }
    }

    fn order(&self, caller: &Caller, action: Action, name: &str, what: &str) -> HostResult<()> {
        if self.side == Side::Client {
            return missing(what);
        }
        let unknown = || HostError::new(ErrorKind::NotFound, format!("there is no `{name}`"));
        if self.state(name) == ResourceState::Absent {
            return Err(unknown());
        }
        let resource = ResourceName::parse(name).map_err(|_| unknown())?;
        let mut orders = lock(&self.orders);
        if orders.len() == MAX_ORDERS {
            let why = format!("{MAX_ORDERS} orders wait for the end of the tick already");
            return Err(HostError::new(ErrorKind::RateLimited, why));
        }
        orders.push(Order {
            by: caller.resource().clone(),
            action,
            resource,
        });
        Ok(())
    }
}

impl Resources for LocalResources {
    fn get_current_name(&self, caller: &Caller) -> HostResult<String> {
        Ok(caller.resource().to_string())
    }

    fn get_state(&self, caller: &Caller, name: &str) -> HostResult<ResourceState> {
        Ok(match self.state(name) {
            // It runs its first lines, and nobody told this host.
            ResourceState::Absent if caller.resource().as_str() == name => ResourceState::Starting,
            state => state,
        })
    }

    fn get_all(&self, _: &Caller) -> HostResult<Vec<(String, ResourceState)>> {
        let states = lock(&self.states);
        Ok(states
            .iter()
            .map(|(name, &it)| (name.clone(), it))
            .collect())
    }

    fn load_file(&self, caller: &Caller, path: &str) -> HostResult<Bytes> {
        let package = caller.package();
        // A script is in the package too, and not for scripts to read.
        let package = package.filter(|it| it.manifest.files.iter().any(|file| file == path));
        match package.and_then(|package| package.read(path)) {
            Some(Ok(bytes)) => Ok(Bytes(bytes)),
            Some(Err(error)) => Err(HostError::new(ErrorKind::NotFound, error.to_string())),
            None => {
                let why = format!("`{path}` is not in the `files` of the manifest");
                Err(HostError::new(ErrorKind::NotFound, why))
            }
        }
    }

    fn ensure(&self, caller: &Caller, name: &str) -> HostResult<()> {
        self.order(caller, Action::Ensure, name, "resources.ensure")
    }

    fn start(&self, caller: &Caller, name: &str) -> HostResult<()> {
        self.order(caller, Action::Start, name, "resources.start")
    }

    fn stop(&self, caller: &Caller, name: &str) -> HostResult<()> {
        self.order(caller, Action::Stop, name, "resources.stop")
    }

    fn restart(&self, caller: &Caller, name: &str) -> HostResult<()> {
        self.order(caller, Action::Restart, name, "resources.restart")
    }
}

/// The scripts of a package for one side, in order, each with its file.
fn sources(
    package: &ResourcePackage,
    side: Side,
) -> std::result::Result<Vec<(&str, String)>, String> {
    let manifest = &package.manifest;
    let own = match side {
        Side::Server => &manifest.server_scripts,
        Side::Client => &manifest.client_scripts,
    };
    let files = manifest.shared_scripts.iter().chain(own);
    let sources = files.map(|file| {
        let source = package.read(file.as_str());
        let source = source.ok_or_else(|| format!("{file} is not in the package"))?;
        let source = source.map_err(|error| error.to_string())?;
        let source = String::from_utf8(source).map_err(|_| format!("{file} is not UTF-8"))?;
        Ok((file.as_str(), source))
    });
    let sources = sources.collect::<std::result::Result<_, String>>();
    sources.map_err(|why| format!("{}: {why}", manifest.name))
}

/// Reads every script of a package without running any, and says where one makes no sense. The rest
/// of what `sixm lint` finds comes from [`sixm_resources::lint()`].
pub fn syntax(package: &ResourcePackage) -> Result<Vec<Finding>> {
    let manifest = &package.manifest;
    let mut findings = Vec::new();
    let mut wrong = |file: &str, line, message| {
        findings.push(Finding {
            level: Level::Error,
            file: file.into(),
            line,
            message,
        });
    };
    let mut read = BTreeMap::new();
    for side in [Side::Client, Side::Server] {
        match sources(package, side) {
            Ok(sources) => read.extend(sources),
            Err(why) => wrong("resource.toml", None, why),
        }
    }
    // Both sides read the same language.
    let clock = Arc::new(SystemClock);
    let vm = Vm::new(&manifest.name, Side::Server, &Config::default(), clock)?;
    for (file, source) in read {
        if let Err(error) = vm.compile(file, &source) {
            wrong(file, Some(error.line), error.message);
        }
    }
    Ok(findings)
}

/// The scripts of a package, read, checked and compiled, so that the thread that runs them does
/// none of that. It can be made on any thread.
pub struct Compiled(Vec<(String, Source)>);

enum Source {
    Bytecode(Vec<u8>),
    /// The compiler refused it. The state reads it again, and says why.
    Text(String),
}

impl Source {
    fn code(&self) -> Code<'_> {
        match self {
            Self::Bytecode(bytes) => Code::Bytecode(bytes),
            Self::Text(text) => Code::Text(text),
        }
    }
}

impl Compiled {
    /// Those `package` has for `side`. Fails when one cannot be read.
    pub fn of(package: &ResourcePackage, side: Side) -> std::result::Result<Self, String> {
        let compiler = Compiler::new();
        let compiled = sources(package, side)?.into_iter().map(|(file, text)| {
            let code = compiler.compile(&text);
            (
                file.to_owned(),
                code.map_or(Source::Text(text), Source::Bytecode),
            )
        });
        Ok(Self(compiled.collect()))
    }
}

impl LuaHost {
    /// As [`Backend::start`], with the scripts of `package` compiled beforehand.
    pub fn start_compiled(
        &mut self,
        package: &Arc<ResourcePackage>,
        compiled: &Compiled,
        capabilities: CapabilitySet,
    ) -> std::result::Result<ResourceId, String> {
        let scripts: Vec<_> = compiled
            .0
            .iter()
            .map(|(file, source)| (file.as_str(), source.code()))
            .collect();
        let manifest = &package.manifest;
        let started = self.start_from(manifest, capabilities, &scripts, Some(Arc::clone(package)));
        started.map_err(|error| error.to_string())
    }
}

fn scripts<'a>(sources: &'a [(&str, String)]) -> impl Iterator<Item = Script<'a>> {
    sources.iter().map(|(file, source)| Script { file, source })
}

impl Backend for LuaHost {
    fn check(&mut self, package: &ResourcePackage) -> std::result::Result<(), String> {
        let sources = sources(package, self.side())?;
        let checked = self.compile(&package.manifest, scripts(&sources));
        checked.map_err(|error| error.to_string())
    }

    fn start(
        &mut self,
        package: &Arc<ResourcePackage>,
        capabilities: CapabilitySet,
    ) -> std::result::Result<ResourceId, String> {
        let compiled = Compiled::of(package, self.side())?;
        self.start_compiled(package, &compiled, capabilities)
    }

    fn stop(&mut self, id: ResourceId) {
        self.stop(id);
    }

    fn take_ended(&mut self) -> Vec<(ResourceId, String)> {
        std::mem::take(&mut self.ended)
    }

    fn note(&mut self, name: &ResourceName, state: &sixm_resources::ResourceState) {
        use sixm_resources::ResourceState as Known;
        let state = match state {
            Known::Absent => {
                lock(&self.served.resources.states).remove(name.as_str());
                return;
            }
            Known::Starting => ResourceState::Starting,
            Known::Started => ResourceState::Started,
            Known::Stopping => ResourceState::Stopping,
            Known::Stopped => ResourceState::Stopped,
            Known::Failed(_) => ResourceState::Failed,
        };
        lock(&self.served.resources.states).insert(name.to_string(), state);
    }
}
