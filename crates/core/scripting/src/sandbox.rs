//! What a script finds in its state, and nothing else (scripting.md §4.2).

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use mlua::chunk::{ChunkMode, Compiler};
use mlua::thread::{ThreadEvent, ThreadStatus, ThreadTriggers};
use mlua::{Function, Lua, LuaString, MultiValue, Result, Table, Thread, Value, Variadic};
use sixm_common::logging::Throttle;
use sixm_resources::ResourceName;

use crate::budget::Meter;
use crate::diagnostics::chunk_name;

/// The guards, which are Luau themselves so that what they raise is text with a line.
const GUARDS: &str = include_str!("sandbox.lua");
/// Them, compiled once for all states: the compiler is a quarter of the time a new one takes.
static COMPILED: LazyLock<Result<Vec<u8>>> = LazyLock::new(|| Compiler::new().compile(GUARDS));

/// Bytes `load` compiles.
const MAX_CHUNK: u32 = 64 << 10;
/// Bytes that `string.find` and `string.split` look for.
const MAX_WANTED: u32 = 256;

/// The globals of a script that are no library.
const BASE: &[&str] = &[
    "_G",
    "_VERSION",
    "assert",
    "collectgarbage",
    "error",
    "getmetatable",
    "ipairs",
    "load",
    "loadstring",
    "next",
    "pairs",
    "pcall",
    "print",
    "rawequal",
    "rawget",
    "rawlen",
    "rawset",
    "select",
    "setmetatable",
    "tonumber",
    "tostring",
    "type",
    "typeof",
    "unpack",
    "xpcall",
];

const LIBRARIES: &[&str] = &[
    "bit32",
    "buffer",
    "coroutine",
    "debug",
    "math",
    "os",
    "string",
    "table",
    "utf8",
    "vector",
];

/// Puts the guards into a new state, and takes the rest away.
///
/// The sandbox mode of Luau is not for this: it caches what a file reads of the globals, and the
/// files of a resource share them.
pub(crate) fn install(
    lua: &Lua,
    resource: &ResourceName,
    max_threads: u32,
    meter: &Arc<Meter>,
) -> Result<Arc<Threads>> {
    let refuse = refuse(resource, meter);
    let host = lua.create_table()?;
    host.set("max_chunk", MAX_CHUNK)?;
    host.set("max_wanted", MAX_WANTED)?;
    let of = refuse.clone();
    host.set(
        "refuse",
        lua.create_function(move |lua, message: String| {
            of(lua, message);
            Ok(())
        })?,
    )?;
    host.set("compile", lua.create_function(compile(resource))?)?;
    host.set("getinfo", lua.create_function(getinfo)?)?;
    let used = |lua: &Lua, ()| Ok(lua.used_memory());
    host.set("used_memory", lua.create_function(used)?)?;
    let guards = COMPILED.as_ref().map_err(Clone::clone)?;
    let guards = lua.load(guards.as_slice()).set_mode(ChunkMode::Binary);
    guards.set_name("=[sixm]").call::<()>(host)?;

    let globals = lua.globals();
    globals.set("print", lua.create_function(print(resource))?)?;
    keep(&globals, |name| {
        BASE.contains(&name) || LIBRARIES.contains(&name)
    })?;
    count_threads(lua, max_threads, meter, refuse)
}

/// Removes the rest of `table`: what a later Luau adds is not there until it is on a list.
fn keep(table: &Table, is_kept: impl Fn(&str) -> bool) -> Result<()> {
    let names = table.pairs::<Value, Value>().map(|pair| Ok(pair?.0));
    for name in names.collect::<Result<Vec<_>>>()? {
        let text = name.as_string().map(LuaString::to_string_lossy);
        if !text.is_some_and(|text| is_kept(&text)) {
            table.raw_set(name, Value::Nil)?;
        }
    }
    Ok(())
}

/// Counts and logs what a script was refused.
fn refuse(resource: &ResourceName, meter: &Arc<Meter>) -> impl Fn(&Lua, String) + Clone + use<> {
    let (resource, meter) = (resource.clone(), Arc::clone(meter));
    let throttle = Arc::new(Throttle::new(Duration::from_secs(1)));
    move |lua, message| {
        if throttle.allow() {
            tracing::warn!(%resource, why = message, "the sandbox refused a call");
        }
        meter.refused(lua, message);
    }
}

/// The coroutines of one state, which may have `most` of them alive.
pub(crate) struct Threads {
    most: u32,
    /// Those that may still be alive, held weakly.
    live: Table,
    /// How many `live` holds. Too high by those a script ran to their end itself since the last
    /// look, or let go: nothing tells.
    known: AtomicU32,
    /// The tick that runs.
    tick: AtomicU64,
    /// The last tick in which a look found no room. There is no other look in it.
    full_in: AtomicU64,
    /// The last tick in which a look collected the whole state.
    collected_in: AtomicU64,
    /// Microseconds of looks outside any run, which nobody has paid for yet.
    unpaid_us: AtomicU64,
}

impl Threads {
    /// Notes the tick that runs from now on.
    pub fn at_tick(&self, tick: u64) {
        self.tick.store(tick, Ordering::Relaxed);
    }

    /// Whether no other one can be made.
    pub fn is_full(&self) -> bool {
        self.known.load(Ordering::Relaxed) >= self.most
    }

    /// Whether a look in this tick found no room, and none came free since.
    pub fn found_no_room(&self) -> bool {
        let tick = self.tick.load(Ordering::Relaxed);
        self.is_full() && self.full_in.load(Ordering::Relaxed) == tick
    }

    /// Makes room for a coroutine that the host saw end, without a look at the others.
    pub fn ended(&self, thread: &Thread) {
        // It cannot fail: taking something out of a table needs no memory.
        if self.live.raw_set(thread, Value::Nil).is_ok() {
            let less = |known: u32| known.checked_sub(1);
            let _ = self
                .known
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, less);
        }
    }

    /// Microseconds that nobody has paid for, once.
    pub fn take_unpaid_us(&self) -> u64 {
        self.unpaid_us.swap(0, Ordering::Relaxed)
    }

    /// Whether there is room for another one. At the limit this looks through all of them, which
    /// finds those a script ran to their end itself. What nobody holds takes a full collection to
    /// find: milliseconds with a large state, so there is one in a tick at most.
    // shortcut: a script that stays within a few of the limit and ends coroutines itself pays a
    // look through all of them for each new one; count their ends in the guards if that shows up.
    fn has_room(&self, lua: &Lua, meter: &Meter) -> Result<bool> {
        if !self.is_full() {
            return Ok(true);
        }
        let tick = self.tick.load(Ordering::Relaxed);
        if self.full_in.load(Ordering::Relaxed) == tick {
            return Ok(false);
        }
        let started = meter.now();
        let enough = self.most.saturating_sub((self.most / 8).max(1));
        let mut count = self.recount()?;
        if count > enough && self.collected_in.swap(tick, Ordering::Relaxed) != tick {
            lua.gc_collect()?;
            count = self.recount()?;
        }
        if count >= self.most {
            self.full_in.store(tick, Ordering::Relaxed);
        }
        self.known.store(count, Ordering::Relaxed);
        if !meter.is_running() {
            let took = u64::try_from(meter.since(started).as_micros()).unwrap_or(u64::MAX);
            self.unpaid_us.fetch_add(took, Ordering::Relaxed);
        }
        Ok(count < self.most)
    }

    /// Forgets the coroutines that have ended and counts the others.
    fn recount(&self) -> Result<u32> {
        let mut count = 0;
        let threads = self.live.pairs::<Thread, bool>().map(|pair| Ok(pair?.0));
        for thread in threads.collect::<Result<Vec<_>>>()? {
            match thread.status() {
                ThreadStatus::Finished | ThreadStatus::Error => {
                    self.live.raw_set(thread, Value::Nil)?;
                }
                _ => count += 1,
            }
        }
        Ok(count)
    }
}

/// Keeps the coroutines of a state within `most`, however they are made.
fn count_threads(
    lua: &Lua,
    most: u32,
    meter: &Arc<Meter>,
    refuse: impl Fn(&Lua, String) + Send + 'static,
) -> Result<Arc<Threads>> {
    let live = lua.create_table()?;
    let weak = lua.create_table()?;
    weak.set("__mode", "k")?;
    live.set_metatable(Some(weak))?;
    let threads = Arc::new(Threads {
        most,
        live,
        known: AtomicU32::new(0),
        tick: AtomicU64::new(0),
        full_in: AtomicU64::new(u64::MAX),
        collected_in: AtomicU64::new(u64::MAX),
        unpaid_us: AtomicU64::new(0),
    });
    let (counted, meter) = (Arc::clone(&threads), Arc::clone(meter));
    lua.set_thread_event_callback(ThreadTriggers::ON_CREATE, move |lua, event| {
        let ThreadEvent::Create(thread) = event else {
            return Ok(());
        };
        if !counted.has_room(lua, &meter)? {
            let message = format!("too many coroutines: {most} are alive");
            // Of those the host makes outside a run it says itself what it did not run.
            if meter.is_running() {
                refuse(lua, message.clone());
            }
            return Err(mlua::Error::runtime(message));
        }
        counted.known.fetch_add(1, Ordering::Relaxed);
        counted.live.raw_set(thread, true)
    });
    Ok(threads)
}

/// A function, or nothing and why.
type Compiled = (Option<Function>, Option<String>);

/// `load`.
fn compile(
    resource: &ResourceName,
) -> impl Fn(&Lua, (LuaString, LuaString)) -> Result<Compiled> + use<> {
    let resource = resource.clone();
    move |lua, (source, name)| {
        // No name can look like the file of another resource.
        let is_plain = |it: char| it.is_ascii_alphanumeric() || "_-. ".contains(it);
        let name = name.to_string_lossy();
        let name = name.replace(|it: char| !is_plain(it), "_");
        let source = source.as_bytes();
        let chunk = lua
            .load(&*source)
            .set_mode(ChunkMode::Text)
            .set_name(chunk_name(&resource, &format!("load({name})")));
        match chunk.into_function() {
            Ok(function) => Ok((Some(function), None)),
            Err(mlua::Error::SyntaxError { message, .. }) => Ok((None, Some(message))),
            Err(other) => Err(other),
        }
    }
}

/// `print`: one line of the log.
fn print(resource: &ResourceName) -> impl Fn(&Lua, Variadic<Value>) -> Result<()> + use<> {
    let resource = resource.clone();
    move |_, values| {
        let texts = values.iter().map(Value::to_string);
        let line = texts.collect::<Result<Vec<_>>>()?.join("\t");
        tracing::info!(%resource, "{line}");
        Ok(())
    }
}

/// `debug.getinfo` with a level or a function, and only the fields that say where something is.
fn getinfo(lua: &Lua, (of, _): (Value, MultiValue)) -> Result<Option<Table>> {
    let info = lua.create_table()?;
    if let Value::Function(function) = &of {
        let found = function.info();
        info.set("source", found.source)?;
        info.set("short_src", found.short_src)?;
        info.set("what", found.what)?;
        info.set("name", found.name)?;
        info.set("nups", found.num_upvalues)?;
        info.set("currentline", -1)?;
        return Ok(Some(info));
    }
    let wrong = || mlua::Error::runtime("debug.getinfo takes a level or a function");
    let level = lua.coerce_integer(of)?.ok_or_else(wrong)?;
    let Ok(level) = usize::try_from(level) else {
        return Ok(None);
    };
    let filled = lua.inspect_stack(level, |debug| {
        let source = debug.source();
        info.set("source", source.source.as_deref())?;
        info.set("short_src", source.short_src.as_deref())?;
        info.set("what", source.what)?;
        info.set("name", debug.names().name.as_deref())?;
        info.set("nups", debug.stack().num_upvalues)?;
        let line = debug.current_line().and_then(|it| i64::try_from(it).ok());
        info.set("currentline", line.unwrap_or(-1))
    });
    filled.transpose().map(|filled| filled.map(|()| info))
}
