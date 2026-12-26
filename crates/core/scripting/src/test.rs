//! The tests of a resource (scripting.md §7.7): the functions of a spec, and running one test after
//! the other in the state of the resource. What drives the ticks, and what stands in for the other
//! side, is `sixm-spec`.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use mlua::{Function, Lua, Value};
use sixm_common::SessionId;
use sixm_proto::ControlMessage;
use sixm_security::ResourceId;
use sixm_security::capability::Side;

use crate::budget::TickBudget;
use crate::call::{Caller, HostResult};
use crate::calls::Ticket;
use crate::convert::{FromScript, IntoScript};
use crate::diagnostics::Origin;
use crate::error::{Error, Result, ScriptError};
use crate::generated::types::{ErrorKind, HostError, Payload, Scalar};
use crate::host::{LuaHost, Script};
use crate::net::Received;
use crate::scheduler::Arguments;
use crate::vm::Code;

/// What the other side of a test says.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    /// The fields of an event, or of the question of a page.
    Fields(Payload),
    /// The body of a page as it is, valid or not.
    Body(Vec<u8>),
    /// The value the convar `name` has from now on, as if the operator had set it.
    Convar(String),
}

/// One `MockEvent` of a test, which waits for the answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Mock {
    /// The number to answer to.
    pub id: u32,
    /// The event, or the callback of the page.
    pub name: String,
    /// What comes with it.
    pub said: Said,
}

/// What a `MockEvent` returns: the answer, or why there is none.
pub type Answer = std::result::Result<Option<Scalar>, String>;

/// What the functions of a spec leave for the host.
#[derive(Default)]
struct Shared {
    /// `None` once the file was read.
    tests: Mutex<Option<Vec<(String, Function)>>>,
    checks: AtomicU32,
    mocks: Mutex<Mocks>,
}

#[derive(Default)]
struct Mocks {
    last: u32,
    new: Vec<Mock>,
    answers: BTreeMap<u32, Answer>,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The tests of one file, in the state of a resource that runs.
pub struct Spec {
    resource: ResourceId,
    tests: Vec<(String, Function)>,
    shared: Arc<Shared>,
}

impl Spec {
    /// The names of its tests, in the order of the file.
    pub fn names(&self) -> impl ExactSizeIterator<Item = &str> {
        self.tests.iter().map(|(name, _)| name.as_str())
    }

    /// How many times a test compared something.
    pub fn checks(&self) -> u32 {
        self.shared.checks.load(Ordering::Relaxed)
    }

    /// What tests want the other side to say since the last time, in order.
    pub fn take_mocks(&self) -> Vec<Mock> {
        std::mem::take(&mut lock(&self.shared.mocks).new)
    }

    /// Answers one of them.
    pub fn answer(&self, id: u32, answer: Answer) {
        lock(&self.shared.mocks).answers.insert(id, answer);
    }
}

impl Shared {
    fn ask(&self, caller: &Caller, name: Value, said: Value) -> HostResult<u32> {
        let name = String::from_script(name, caller).map_err(|fault| fault.at("name"))?;
        let said = match said {
            Value::String(body) => Said::Body(body.as_bytes().to_vec()),
            said => Said::Fields(
                Payload::from_script(said, caller).map_err(|fault| fault.at("payload"))?,
            ),
        };
        Ok(self.mock(name, said))
    }

    fn ask_convar(&self, caller: &Caller, name: Value, value: Value) -> HostResult<u32> {
        let name = String::from_script(name, caller).map_err(|fault| fault.at("name"))?;
        let value = String::from_script(value, caller).map_err(|fault| fault.at("value"))?;
        Ok(self.mock(name, Said::Convar(value)))
    }

    fn mock(&self, name: String, said: Said) -> u32 {
        let mut mocks = lock(&self.mocks);
        mocks.last += 1;
        let id = mocks.last;
        mocks.new.push(Mock { id, name, said });
        id
    }

    /// Makes the functions of a spec globals of the state.
    fn install(self: &Arc<Self>, lua: &Lua, caller: Arc<Caller>) -> mlua::Result<()> {
        let of = Arc::clone(self);
        let note = lua.create_function(move |_, (name, run): (String, Function)| {
            let mut tests = lock(&of.tests);
            Ok(tests.as_mut().map(|it| it.push((name, run))).is_some())
        })?;
        let of = Arc::clone(self);
        let count = lua.create_function(move |_, ()| {
            of.checks.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })?;
        let (of, by) = (Arc::clone(self), Arc::clone(&caller));
        let convar = lua.create_function(move |lua, (name, value): (Value, Value)| {
            Ok(match of.ask_convar(&by, name, value) {
                Ok(id) => (true, id.into_script(lua)?),
                Err(error) => (false, error.to_string().into_script(lua)?),
            })
        })?;
        let of = Arc::clone(self);
        let ask = lua.create_function(move |lua, (name, said): (Value, Value)| {
            Ok(match of.ask(&caller, name, said) {
                Ok(id) => (true, id.into_script(lua)?),
                Err(error) => (false, error.to_string().into_script(lua)?),
            })
        })?;
        let of = Arc::clone(self);
        let answer = lua.create_function(move |lua, id: u32| {
            let answer = lock(&of.mocks).answers.remove(&id);
            Ok(match answer {
                None => (false, Value::Nil, Value::Nil),
                Some(Ok(value)) => (true, value.into_script(lua)?, Value::Nil),
                Some(Err(why)) => (true, Value::Nil, why.into_script(lua)?),
            })
        })?;
        let functions = lua.load(include_str!("test.lua")).set_name("=[sixm.test]");
        functions.call((note, count, ask, answer, convar))
    }
}

impl LuaHost {
    /// Reads a file of tests in the state of a resource that runs, after its scripts. A file that
    /// fails has no tests.
    pub fn read_spec(&mut self, resource: ResourceId, file: Script<'_>) -> Result<Spec> {
        let target = self.running().get(resource);
        let target = target.ok_or(Error::NotRunning(resource))?;
        let shared = Arc::new(Shared {
            tests: Mutex::new(Some(Vec::new())),
            ..Shared::default()
        });
        let (vm, caller) = (target.vm, target.caller);
        let installed = shared.install(vm.lua(), Arc::clone(&caller));
        installed.map_err(|source| Error::State {
            resource: caller.resource().clone(),
            source,
        })?;
        let mut whole = TickBudget::new(self.running().tick(), self.slice());
        let ran = vm.start(&mut whole, file.file, Code::Text(file.source));
        self.take_faults();
        // It cannot yield, and a start always has room.
        let _ = ran.map_err(Error::Script)?;
        let tests = lock(&shared.tests).take().unwrap_or_default();
        Ok(Spec {
            resource,
            tests,
            shared,
        })
    }

    /// Starts a test, by its place in the file. It runs in the ticks from now on.
    pub fn start_test(&mut self, spec: &Spec, index: usize) -> HostResult<Ticket> {
        let caller = self.resource(spec.resource)?.caller;
        let missing = || HostError::new(ErrorKind::NotFound, format!("there is no test {index}"));
        let (_, run) = spec.tests.get(index).ok_or_else(missing)?;
        self.call_later(&caller, &Origin::TEST, run.clone(), Arguments::Nothing)
    }

    /// Says an event of the other side, checked as if it had come from there: from the client `from`
    /// on a server, and from the server on a client. The error is that of who would send it.
    pub fn say(
        &mut self,
        resource: ResourceId,
        from: SessionId,
        event: &str,
        payload: &Payload,
    ) -> HostResult<Received> {
        let caller = self.resource(resource)?.caller;
        let net = self.served.events.net();
        let (id, payload) = net.encode_inbound(&caller, event, payload)?;
        if self.side() == Side::Server {
            return Ok(self.receive(from, resource, id, &payload));
        }
        let message = ControlMessage::NetEvent {
            resource: resource.0,
            event: id.0,
            payload,
        };
        let passed = net.hear(&message);
        Ok(passed.map_or(Received::Dropped, |passed| self.deliver(&passed, None)))
    }

    /// How a test ended, once it did.
    pub fn end_of_test(&mut self, ticket: Ticket) -> Option<std::result::Result<(), ScriptError>> {
        let ended = self.calls.take(ticket)?;
        Some(ended.map(|_| ()))
    }

    /// Whether a test can still end. It cannot once its resource was stopped.
    pub fn is_test_alive(&self, ticket: Ticket) -> bool {
        self.calls.is_open(ticket)
    }
}
