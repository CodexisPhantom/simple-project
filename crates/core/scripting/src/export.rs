//! Functions a resource offers to the others (scripting.md §10.2). A call runs at once, in the
//! state of the resource that has the function, while the one that calls waits.

use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Weak};

use mlua::{MultiValue, Value};
use sixm_resources::manifest::ExportDecl;
use sixm_resources::manifest::export::RETURNED;

use crate::budget::Meter;
use crate::call::{Caller, HostResult, too_much};
use crate::convert::{FromScript, IntoScript};
use crate::error::{Error, Result, ScriptError};
use crate::generated::api::{Exports, Resources};
use crate::generated::types::{
    ErrorKind, ExportId, HandlerId, HostError, Payload, ResourceState, Scalar,
};
use crate::running::{Resource, Running};
use crate::typed::Signature;
use crate::vm::Outcome;

/// An export of the manifest, and the function that is it.
#[derive(Debug)]
pub(crate) struct Export {
    name: String,
    params: Signature,
    returns: Signature,
    /// 0 until a script registers it.
    handler: AtomicU32,
}

impl Export {
    pub(crate) fn declare(declared: &ExportDecl) -> Result<Self> {
        let signature = |fields| {
            let signature = Signature::declare(fields);
            signature.map_err(|why| Error::Declaration {
                of: format!("export `{}`", declared.name),
                why,
            })
        };
        Ok(Self {
            name: declared.name.clone(),
            params: signature(declared.param_fields()?)?,
            returns: signature(declared.return_fields()?)?,
            handler: AtomicU32::new(0),
        })
    }

    /// The arguments by name. A script gives them by position, which its field name then is.
    fn by_name(&self, mut args: Payload) -> HostResult<Payload> {
        let fields = self.params.names();
        for (name, _) in &mut args.fields {
            if fields.contains(name) {
                continue;
            }
            let position = name.parse::<usize>().ok().and_then(|it| it.checked_sub(1));
            match position.map(|it| fields.get(it)) {
                Some(Some(field)) => *name = Arc::clone(field),
                Some(None) => {
                    let (most, name) = (fields.len(), &self.name);
                    let why = format!("`{name}` takes at most {most} arguments");
                    return Err(HostError::new(ErrorKind::InvalidArgument, why));
                }
                // The check knows no such field, and says so.
                None => {}
            }
        }
        Ok(args)
    }
}

pub(crate) struct LocalExports {
    running: Weak<Running>,
    /// Knows the resources that do not run.
    states: Arc<dyn Resources>,
    max_depth: u8,
    /// How many calls are inside each other now.
    depth: AtomicU8,
}

/// Counts something for as long as it lasts.
struct Inside<'a>(&'a AtomicU8);

impl<'a> Inside<'a> {
    fn new(count: &'a AtomicU8) -> (Self, u8) {
        let count_now = count.fetch_add(1, Ordering::Relaxed) + 1;
        (Self(count), count_now)
    }
}

impl Drop for Inside<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn list<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<_> = names.map(|name| format!("`{name}`")).collect();
    if names.is_empty() {
        return "none".to_owned();
    }
    names.join(", ")
}

/// Says that `caller` declares none of this name, and which ones it does.
pub(crate) fn undeclared<'a>(
    caller: &Caller,
    kind: &str,
    name: &str,
    declared: impl Iterator<Item = &'a str>,
) -> HostError {
    let (resource, declared) = (caller.resource(), list(declared));
    let why = format!("`{resource}` declares no {kind} `{name}`; it has {declared}");
    HostError::new(ErrorKind::NotFound, why)
}

impl LocalExports {
    pub(crate) fn new(running: &Arc<Running>, states: Arc<dyn Resources>, max_depth: u8) -> Self {
        Self {
            running: Arc::downgrade(running),
            states,
            max_depth,
            depth: AtomicU8::new(0),
        }
    }

    fn absent(&self, caller: &Caller, name: &str) -> HostError {
        let state = match self.states.get_state(caller, name) {
            Ok(ResourceState::Absent) => "is not on this server".to_owned(),
            Ok(state) => format!("is {}", state.as_str()),
            Err(_) => "does not run".to_owned(),
        };
        HostError::new(ErrorKind::NotStarted, format!("`{name}` {state}"))
    }
}

/// What a function of a script returned, which has to be what `declared` says.
pub(crate) fn returned(
    caller: &Caller,
    declared: &Signature,
    value: Option<Value>,
) -> HostResult<Option<Scalar>> {
    let value = value.filter(|value| !value.is_nil());
    let value = value.map(|value| Scalar::from_script(value, caller));
    let value = value.transpose().map_err(|fault| fault.at(RETURNED))?;
    let given = value.map(|it| (answer_name(declared), it));
    let checked = declared.check(given.as_slice());
    let checked = checked.map_err(|why| HostError::new(ErrorKind::SchemaMismatch, why))?;
    Ok(checked.into_iter().flatten().next())
}

/// The name of the one value an answer has, which one that declares none refuses.
fn answer_name(declared: &Signature) -> Arc<str> {
    let name = declared.names().first().map(Arc::clone);
    name.unwrap_or_else(|| RETURNED.into())
}

fn answer(
    export: &Export,
    Resource { caller, .. }: &Resource,
    value: Value,
) -> HostResult<Payload> {
    let value = returned(caller, &export.returns, Some(value)).map_err(|error| {
        if error.kind != ErrorKind::SchemaMismatch {
            return error;
        }
        let (resource, name) = (caller.resource(), &export.name);
        let why = format!("what `{name}` of `{resource}` answered: {}", error.message);
        HostError::new(error.kind, why)
    })?;
    let fields = value.map(|it| (answer_name(&export.returns), it));
    let fields = fields.into_iter().collect();
    Ok(Payload { fields })
}

/// What the script that called gets to know. The file and the line are those of the other script.
fn told(error: &ScriptError) -> HostError {
    let yielded = ErrorKind::ExportYielded;
    if let Some(why) = error.message.strip_prefix(yielded.as_str()) {
        return HostError::new(yielded, why.trim_start_matches(": "));
    }
    let kind = match error.kind {
        crate::error::ErrorKind::Budget => ErrorKind::BudgetExceeded,
        crate::error::ErrorKind::MemoryLimit => ErrorKind::MemoryExceeded,
        _ => ErrorKind::ExportFailed,
    };
    HostError::new(kind, error.to_string())
}

impl Exports for LocalExports {
    fn register(&self, caller: &Caller, name: &str, handler: HandlerId) -> HostResult<ExportId> {
        let exports = &caller.declared().exports;
        let Some(index) = exports.iter().position(|export| export.name == name) else {
            caller.release(handler);
            let declared = exports.iter().map(|export| export.name.as_str());
            return Err(undeclared(caller, "export", name, declared));
        };
        let before = exports[index].handler.swap(handler.0, Ordering::Relaxed);
        if before != 0 && before != handler.0 {
            caller.release(HandlerId(before));
        }
        // At most 128 are declared.
        Ok(ExportId(u32::try_from(index + 1).unwrap_or(u32::MAX)))
    }

    fn call(
        &self,
        caller: &Caller,
        resource_name: &str,
        name: &str,
        args: Payload,
    ) -> HostResult<Payload> {
        let absent = || self.absent(caller, resource_name);
        let running = self.running.upgrade().ok_or_else(absent)?;
        let target = running.named(resource_name).ok_or_else(absent)?;
        self.ask(&running, &target, name, args, Some(caller.meter()))
    }
}

impl LocalExports {
    /// Calls an export of `target`. `by` is the meter of the script that waits for the answer,
    /// `None` when the host itself asks.
    pub(crate) fn ask(
        &self,
        running: &Running,
        target: &Resource,
        name: &str,
        args: Payload,
        by: Option<&Meter>,
    ) -> HostResult<Payload> {
        let (_inside, depth) = Inside::new(&self.depth);
        if depth > self.max_depth {
            let max = self.max_depth;
            let why = format!("exports call each other {depth} deep, and {max} is the most");
            return Err(HostError::new(ErrorKind::InvalidArgument, why));
        }
        let to = &target.caller;
        let resource = to.resource();

        let exports = &to.declared().exports;
        let export = exports.iter().find(|export| export.name == name);
        let export = export.ok_or_else(|| {
            let declared = exports.iter().map(|export| export.name.as_str());
            undeclared(to, "export", name, declared)
        })?;
        let handler = HandlerId(export.handler.load(Ordering::Relaxed));
        let function = to.handlers().get(handler).map_err(too_much)?;
        let function = function.ok_or_else(|| {
            let why = format!("`{resource}` declares `{name}` and did not register it");
            HostError::new(ErrorKind::NotFound, why)
        })?;

        let args = export.params.check(&export.by_name(args)?.fields);
        let args = args.map_err(|why| HostError::new(ErrorKind::SchemaMismatch, why))?;
        let thread = to.thread_of(&function)?;
        let arguments = to.values(args)?;
        let ran = {
            let _inside = Inside::new(to.answering());
            let tick = running.tick();
            target.vm.call(tick, &thread, arguments, by)
        };
        match ran {
            Ok((Outcome::Finished, returned)) => {
                to.meter().counts().exports.add();
                answer(export, target, returned)
            }
            Ok(_) => {
                let why = format!("`{name}` of `{resource}` yielded, and it has to answer");
                Err(HostError::new(ErrorKind::ExportYielded, why))
            }
            Err(error) => {
                let told = told(&error);
                running.note_fault(to.id(), *error);
                Err(told)
            }
        }
    }
}

impl Caller {
    /// Values for a function of this state. One that is missing is `nil`.
    pub(crate) fn values(&self, values: Vec<Option<Scalar>>) -> HostResult<MultiValue> {
        let Some(lua) = self.handlers().lua() else {
            return Ok(MultiValue::new());
        };
        let mut arguments = MultiValue::with_capacity(values.len());
        for value in values {
            let value = value.map_or(Ok(Value::Nil), |it| it.into_script(&lua));
            arguments.push_back(value.map_err(too_much)?);
        }
        Ok(arguments)
    }
}
