//! The Lua state of one resource on one side.

use std::sync::Arc;

use mlua::chunk::ChunkMode;
use mlua::{Lua, LuaOptions, MultiValue, StdLib, Thread, VmState};
use sixm_resources::ResourceName;
use sixm_security::capability::Side;
use sixm_telemetry::Clock;

use crate::budget::{Ended, Meter, Place, TickBudget};
use crate::config::Config;
use crate::error::{Error, ErrorKind, Result, ScriptError};
use crate::generated::types::HostError;
use crate::sandbox;

/// Between the message of an error and its trace.
const TRACE: &str = "\nstack traceback:\n";

/// How an error of the host starts when the resource lacks a capability.
const DENIED: &str = "capability-denied: ";

/// Whether a script ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum Outcome {
    /// To its end.
    Finished,
    /// Until it waits for something.
    Yielded,
    /// Not at all: the tick has no time left.
    Deferred,
}

/// The state of one resource. Scripts of other resources cannot reach it, and none of its errors
/// leaves it.
pub struct Vm {
    lua: Lua,
    resource: ResourceName,
    side: Side,
    config: Config,
    meter: Arc<Meter>,
}

impl Vm {
    /// An empty state with the sandbox, the memory cap and the CPU budget of `side`.
    pub fn new(
        resource: &ResourceName,
        side: Side,
        config: &Config,
        clock: Arc<dyn Clock>,
    ) -> Result<Self> {
        let most = usize::try_from(config.max_memory(side)).unwrap_or(usize::MAX);
        let meter = Arc::new(Meter::new(clock, config.check_stride, most));
        let make = || {
            let lua = Lua::new_with(StdLib::ALL_SAFE, LuaOptions::new())?;
            sandbox::install(&lua, resource, config.max_threads_per_resource, &meter)?;
            let of = Arc::clone(&meter);
            lua.set_interrupt(move |lua| of.step(lua).map(|()| VmState::Continue));
            lua.set_memory_limit(most)?;
            Ok(lua)
        };
        let lua = make().map_err(|source| Error::State {
            resource: resource.clone(),
            source,
        })?;
        Ok(Self {
            lua,
            resource: resource.clone(),
            side,
            config: config.clone(),
            meter,
        })
    }

    /// Runs `source`, the content of `file` in the package, within what is left of `tick`.
    pub fn run(
        &self,
        tick: &mut TickBudget,
        file: &str,
        source: &str,
    ) -> std::result::Result<Outcome, Box<ScriptError>> {
        self.within(tick, |begin| {
            let chunk = self.lua.load(source).set_mode(ChunkMode::Text);
            let chunk = chunk.set_name(format!("@{}/{file}", self.resource));
            let main = chunk.into_function();
            // The tick pays for the compiler, but a long file still gets its time to run.
            begin();
            let thread = main.and_then(|main| self.lua.create_thread(main))?;
            match go_on(&thread, MultiValue::new())? {
                Outcome::Yielded => {
                    let why = "attempt to yield from outside a coroutine";
                    Err(mlua::Error::runtime(why))
                }
                outcome => Ok(outcome),
            }
        })
    }

    /// Lets `thread` go on until it yields or ends. One that starts gets the `arguments`.
    pub(crate) fn resume(
        &self,
        tick: &mut TickBudget,
        thread: &Thread,
        arguments: MultiValue,
    ) -> std::result::Result<Outcome, Box<ScriptError>> {
        self.within(tick, |begin| {
            begin();
            go_on(thread, arguments)
        })
    }

    /// Calls `work` with the time of one script, which starts when `work` says so.
    fn within(
        &self,
        tick: &mut TickBudget,
        work: impl FnOnce(&dyn Fn()) -> mlua::Result<Outcome>,
    ) -> std::result::Result<Outcome, Box<ScriptError>> {
        if !tick.asks_room() {
            return Ok(Outcome::Deferred);
        }
        let most = self.config.cpu_deadline(self.side);
        let started = self.meter.now();
        let ran = work(&|| self.meter.begin(most));
        let ended = self.meter.end();
        tick.charge(self.meter.since(started), ran.is_ok());
        ran.map_err(|error| {
            let error = self.explain(error, ended);
            match error.kind {
                ErrorKind::Budget => self.meter.overran(tick.number()),
                ErrorKind::MemoryLimit => self.meter.was_full(),
                _ => {}
            }
            Box::new(error)
        })
    }

    /// Whether the resource ran out of time or memory so often that it is to be stopped.
    pub fn is_hopeless(&self) -> bool {
        self.meter.is_hopeless()
    }

    /// Calls the sandbox refused so far.
    pub fn violations(&self) -> u64 {
        self.meter.refusals()
    }

    /// Bytes the state holds.
    pub fn used_memory(&self) -> usize {
        self.lua.used_memory()
    }

    /// The state itself, for the functions of the host that go into it.
    pub fn lua(&self) -> &Lua {
        &self.lua
    }

    /// An error of the host itself on behalf of the resource, which no line of a script raised.
    pub(crate) fn host_error(&self, error: &HostError) -> ScriptError {
        ScriptError {
            resource: self.resource.clone(),
            side: self.side,
            file: "".into(),
            line: 0,
            kind: ErrorKind::Runtime,
            message: error.to_string(),
            trace: String::new(),
        }
    }

    fn explain(&self, error: mlua::Error, ended: Ended) -> ScriptError {
        let (place, kind, message) = if let Some(place) = ended.spent {
            let time = self.config.cpu_deadline(self.side);
            let message = format!("CPU budget exceeded ({time:?} per tick)");
            (place, ErrorKind::Budget, message)
        } else if is_out_of_memory(&error) {
            let mib = self.config.max_memory(self.side) as f64 / f64::from(1 << 20);
            let mut place = ended.filling.unwrap_or_default();
            if place.trace.is_empty() {
                "(there was no memory left for one)".clone_into(&mut place.trace);
            }
            let message = format!("memory limit exceeded ({mib} MiB)");
            (place, ErrorKind::MemoryLimit, message)
        } else {
            let (place, message) = read(&error);
            // What a script caught is not what ended it.
            match ended.refusal.filter(|it| message.ends_with(&it.0)) {
                Some((refusal, place)) => (place, ErrorKind::Sandbox, refusal),
                None if message.starts_with(DENIED) => {
                    (place, ErrorKind::CapabilityDenied, message)
                }
                None => (place, ErrorKind::Runtime, message),
            }
        };
        let of_resource = format!("{}/", self.resource);
        let file = place.chunk.strip_prefix(&of_resource);
        let title = "stack traceback:\n";
        ScriptError {
            resource: self.resource.clone(),
            side: self.side,
            file: file.unwrap_or(&place.chunk).into(),
            line: place.line,
            kind,
            message,
            trace: place.trace.trim_start_matches(title).to_owned(),
        }
    }
}

/// Lets a coroutine run once.
fn go_on(thread: &Thread, arguments: MultiValue) -> mlua::Result<Outcome> {
    thread.resume::<()>(arguments)?;
    Ok(if thread.is_resumable() {
        Outcome::Yielded
    } else {
        Outcome::Finished
    })
}

fn is_out_of_memory(error: &mlua::Error) -> bool {
    match error {
        mlua::Error::MemoryError(_) => true,
        mlua::Error::CallbackError { cause, .. } => is_out_of_memory(cause),
        _ => false,
    }
}

/// Takes the text of an error apart: `<resource>/<file>:<line>: <message>`, then the trace.
fn read(error: &mlua::Error) -> (Place, String) {
    let text = match error {
        mlua::Error::RuntimeError(text) => text.clone(),
        mlua::Error::SyntaxError { message, .. } => message.clone(),
        mlua::Error::CallbackError { traceback, cause } => {
            let cause = cause.to_string();
            format!(
                "{}\n{traceback}",
                cause.trim_start_matches("runtime error: ")
            )
        }
        other => other.to_string(),
    };
    let (text, trace) = text.split_once(TRACE).unwrap_or((&text, ""));
    let (chunk, line, message) = position(text).unwrap_or_else(|| {
        // The host raised it: the first line of a script in the trace is the one that called.
        let calls = trace.lines().map(str::trim_start);
        let mut calls = calls.filter(|call| !call.starts_with('['));
        let (chunk, line, _) = calls.find_map(position).unwrap_or_default();
        (chunk, line, text)
    });
    let place = Place {
        chunk: chunk.to_owned(),
        line,
        trace: trace.to_owned(),
    };
    (place, message.to_owned())
}

/// `<chunk>:<line>: <rest>`.
fn position(text: &str) -> Option<(&str, u32, &str)> {
    let (chunk, rest) = text.split_once(':')?;
    let (line, rest) = rest.split_once(": ")?;
    Some((chunk, line.parse().ok()?, rest))
}
