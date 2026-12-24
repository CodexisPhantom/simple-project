//! The Lua state of one resource on one side.

use std::sync::Arc;
use std::time::Duration;

use mlua::chunk::ChunkMode;
use mlua::{FromLuaMulti, IntoLuaMulti};
use mlua::{Function, Lua, LuaOptions, MultiValue, StdLib, Thread, Value, VmState};
use sixm_resources::ResourceName;
use sixm_security::capability::Side;
use sixm_telemetry::Clock;

use crate::budget::{Ended, Meter, TickBudget};
use crate::config::Config;
use crate::diagnostics::{self, Origin};
use crate::error::{Error, ErrorKind, Result, ScriptError};
use crate::generated::types::HostError;
use crate::sandbox::{self, Threads};
use crate::scheduler::Arguments;
use crate::scheduler::LEAST_PENDING;

/// The code of one file, as the state takes it.
#[derive(Clone, Copy)]
pub(crate) enum Code<'a> {
    Text(&'a str),
    /// Compiled here by [`Compiled::of`](crate::Compiled::of). Never anything that came from
    /// outside: the state does not check it.
    Bytecode(&'a [u8]),
}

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
    threads: Arc<Threads>,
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
            let threads = sandbox::install(&lua, resource, config.max_threads(side), &meter)?;
            let of = Arc::clone(&meter);
            lua.set_interrupt(move |lua| of.step(lua).map(|()| VmState::Continue));
            lua.set_memory_limit(most)?;
            Ok((lua, threads))
        };
        let (lua, threads) = make().map_err(|source| Error::State {
            resource: resource.clone(),
            source,
        })?;
        Ok(Self {
            lua,
            resource: resource.clone(),
            side,
            config: config.clone(),
            meter,
            threads,
        })
    }

    /// Runs `source`, the content of `file` in the package, within what is left of `tick`.
    pub fn run(
        &self,
        tick: &mut TickBudget,
        file: &str,
        source: &str,
    ) -> std::result::Result<Outcome, Box<ScriptError>> {
        let most = self.config.cpu_deadline(self.side);
        self.run_for(most, tick, file, Code::Text(source))
    }

    /// The same, with the time all scripts of a tick have: a start does more than any tick after it.
    pub(crate) fn start(
        &self,
        tick: &mut TickBudget,
        file: &str,
        code: Code<'_>,
    ) -> std::result::Result<Outcome, Box<ScriptError>> {
        let most = self.config.slice(self.side);
        let most = most.max(self.config.cpu_deadline(self.side));
        self.run_for(most, tick, file, code)
    }

    fn run_for(
        &self,
        most: Duration,
        tick: &mut TickBudget,
        file: &str,
        code: Code<'_>,
    ) -> std::result::Result<Outcome, Box<ScriptError>> {
        self.within(most, tick, &Origin::CHUNK, |begin| {
            let main = self.load(file, code);
            // The tick pays for the compiler, but a long file still gets its time to run.
            begin();
            let thread = main.and_then(|main| self.lua.create_thread(main))?;
            match self.go_on::<MultiValue>(&thread, ())?.0 {
                Outcome::Yielded => {
                    let why = "attempt to yield from outside a coroutine";
                    Err(mlua::Error::runtime(why))
                }
                outcome => Ok(outcome),
            }
        })
    }

    /// Reads `source` as [`Vm::run`] would, and does not run it.
    pub(crate) fn compile(
        &self,
        file: &str,
        source: &str,
    ) -> std::result::Result<(), Box<ScriptError>> {
        let read = self.load(file, Code::Text(source));
        let most = self.config.cpu_deadline(self.side);
        let explain = |error| self.explain(error, Ended::default(), &Origin::CHUNK, most);
        read.map(|_| ()).map_err(|error| Box::new(explain(error)))
    }

    fn load(&self, file: &str, code: Code<'_>) -> mlua::Result<Function> {
        let chunk = match code {
            Code::Text(source) => self.lua.load(source).set_mode(ChunkMode::Text),
            Code::Bytecode(bytes) => self.lua.load(bytes).set_mode(ChunkMode::Binary),
        };
        let chunk = chunk.set_name(diagnostics::chunk_name(&self.resource, file));
        chunk.into_function()
    }

    /// Lets `thread`, which came from `origin`, go on until it yields or ends, and says with what. One
    /// that starts gets the `arguments`.
    pub(crate) fn resume(
        &self,
        tick: &mut TickBudget,
        thread: &Thread,
        arguments: Arguments,
        origin: &Origin,
    ) -> std::result::Result<(Outcome, MultiValue), Box<ScriptError>> {
        let mut gave = MultiValue::new();
        let most = self.config.cpu_deadline(self.side);
        let outcome = self.within(most, tick, origin, |begin| {
            begin();
            // Each as a tuple, which goes on the stack without a list in between.
            let (outcome, values) = match arguments {
                Arguments::Nothing => self.go_on(thread, ()),
                Arguments::One(first) => self.go_on(thread, first),
                Arguments::Two([first, second]) => self.go_on(thread, (first, second)),
                Arguments::Three([first, second, third]) => {
                    self.go_on(thread, (first, second, third))
                }
            }?;
            gave = values;
            Ok(outcome)
        })?;
        Ok((outcome, gave))
    }

    /// Runs `thread` for a script of another resource, which waits for the answer. It has the time
    /// of this resource, but not beyond the end of the run of the other one, whose meter is `other`.
    /// Without one the host itself asks.
    pub(crate) fn call(
        &self,
        tick: u64,
        thread: &Thread,
        arguments: MultiValue,
        other: Option<&Meter>,
    ) -> std::result::Result<(Outcome, Value), Box<ScriptError>> {
        self.threads.at_tick(tick);
        // A state that waits for an export may be called itself. Its clock runs already.
        let is_inside = self.meter.is_running();
        let outer = self.meter.counts().began();
        let most = self.config.cpu_deadline(self.side);
        let started = self.meter.now();
        if !is_inside {
            let own = self.meter.after(most);
            let end = other.map_or(own, |other| own.min(other.deadline()));
            self.meter.begin_until(end);
        }
        let ran = self.go_on(thread, arguments);
        let ended = if is_inside {
            Ended::default()
        } else {
            self.meter.end()
        };
        let took = self.meter.since(started);
        self.meter.counts().ended(micros(took), outer);
        if let Some(other) = other {
            other.counts().lent(micros(took));
        }
        ran.map_err(|error| {
            let is_excused = ended.is_excused;
            let error = self.explain(error, ended, &Origin::EXPORT, most);
            match error.kind {
                // The other one began earlier, so its time is always over first. Who used most of
                // it is to blame, and only that one.
                ErrorKind::Budget if is_excused || took >= most / 2 => {
                    if let Some(other) = other {
                        other.excuse();
                    }
                    if !is_excused {
                        self.meter.overran(tick);
                    }
                }
                ErrorKind::MemoryLimit => self.meter.was_full(),
                _ => {}
            }
            Box::new(error)
        })
    }

    /// What the state may use, and has used in the current run.
    pub(crate) fn meter(&self) -> &Arc<Meter> {
        &self.meter
    }

    /// Calls `work` with `most` of time, which starts when `work` says so.
    fn within(
        &self,
        most: Duration,
        tick: &mut TickBudget,
        origin: &Origin,
        work: impl FnOnce(&dyn Fn()) -> mlua::Result<Outcome>,
    ) -> std::result::Result<Outcome, Box<ScriptError>> {
        if !tick.asks_room() {
            return Ok(Outcome::Deferred);
        }
        self.threads.at_tick(tick.number());
        let started = self.meter.now();
        let outer = self.meter.counts().began();
        let ran = work(&|| self.meter.begin(most));
        let ended = self.meter.end();
        let took = self.meter.since(started);
        self.meter.counts().ended(micros(took), outer);
        tick.charge(took, ran.is_ok());
        ran.map_err(|error| {
            let is_excused = ended.is_excused;
            let error = self.explain(error, ended, origin, most);
            match error.kind {
                ErrorKind::Budget if is_excused => {}
                ErrorKind::Budget => self.meter.overran(tick.number()),
                ErrorKind::MemoryLimit => self.meter.was_full(),
                _ => {}
            }
            Box::new(error)
        })
    }

    /// Lets a coroutine run once. What it yields or returns comes with it.
    fn go_on<R: FromLuaMulti>(
        &self,
        thread: &Thread,
        arguments: impl IntoLuaMulti,
    ) -> mlua::Result<(Outcome, R)> {
        let resumed = thread.resume::<R>(arguments);
        let outcome = if thread.is_resumable() {
            Outcome::Yielded
        } else {
            self.threads.ended(thread);
            Outcome::Finished
        };
        Ok((outcome, resumed?))
    }

    /// The coroutines of the state.
    pub(crate) fn threads(&self) -> &Threads {
        &self.threads
    }

    /// Coroutines the resource may have alive.
    pub(crate) fn max_threads(&self) -> u32 {
        self.config.max_threads(self.side)
    }

    /// Handlers of the resource that may wait for their turn. Each becomes a coroutine, and an
    /// operator who allows more of those allows more of these.
    pub(crate) fn max_pending(&self) -> usize {
        usize::try_from(self.max_threads()).map_or(usize::MAX, |it| it.max(LEAST_PENDING))
    }

    /// Whether the resource ran out of time or memory so often that it is to be stopped.
    pub fn is_hopeless(&self) -> bool {
        self.meter.is_hopeless()
    }

    /// Calls the sandbox refused so far.
    pub fn violations(&self) -> u64 {
        self.meter.refusals()
    }

    /// Where its scripts run.
    pub fn side(&self) -> Side {
        self.side
    }

    /// Bytes the state may hold.
    pub fn max_memory(&self) -> usize {
        usize::try_from(self.config.max_memory(self.side)).unwrap_or(usize::MAX)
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
        let message = error.to_string();
        self.error(diagnostics::kind_of(&message), message)
    }

    fn error(&self, kind: ErrorKind, message: String) -> ScriptError {
        ScriptError {
            resource: self.resource.clone(),
            side: self.side,
            file: "".into(),
            line: 0,
            kind,
            message,
            trace: String::new(),
        }
    }

    fn explain(
        &self,
        error: mlua::Error,
        ended: Ended,
        origin: &Origin,
        most: Duration,
    ) -> ScriptError {
        if let Some(place) = ended.spent {
            let per = if most > self.config.cpu_deadline(self.side) {
                "to start"
            } else {
                "per tick"
            };
            let message = format!("CPU budget exceeded ({most:?} {per})");
            return self.error(ErrorKind::Budget, message).at(&place, origin);
        }
        if is_out_of_memory(&error) {
            let mib = self.config.max_memory(self.side) as f64 / f64::from(1 << 20);
            let mut place = ended.filling.unwrap_or_default();
            if place.trace.is_empty() {
                "(there was no memory left for one)".clone_into(&mut place.trace);
            }
            let message = format!("memory limit exceeded ({mib} MiB)");
            let error = self.error(ErrorKind::MemoryLimit, message);
            return error.at(&place, origin);
        }
        let (place, message) = diagnostics::read(&error);
        // What a script caught is not what ended it.
        match ended.refusal.filter(|it| message.ends_with(&it.0)) {
            Some((refusal, place)) => self.error(ErrorKind::Sandbox, refusal).at(&place, origin),
            None => {
                let kind = diagnostics::kind_of(&message);
                self.error(kind, message).at(&place, origin)
            }
        }
    }
}

fn micros(took: Duration) -> u64 {
    u64::try_from(took.as_micros()).unwrap_or(u64::MAX)
}

fn is_out_of_memory(error: &mlua::Error) -> bool {
    match error {
        mlua::Error::MemoryError(_) => true,
        mlua::Error::CallbackError { cause, .. } => is_out_of_memory(cause),
        _ => false,
    }
}
