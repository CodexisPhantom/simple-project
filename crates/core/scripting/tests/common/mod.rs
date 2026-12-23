//! What the tests of the Lua host share.
#![allow(dead_code, reason = "not every test binary wants all of it")]

use std::fmt::Debug;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use sixm_resources::{Manifest, ResourceName};
use sixm_scripting::{Config, Outcome, ScriptError, TickBudget, Vm};
use sixm_security::capability::Side;
use sixm_telemetry::{Clock, MonotonicUs, SystemClock};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

/// More time than a test takes: a debug build is slow.
pub fn roomy() -> Config {
    Config {
        cpu_deadline_server: Duration::from_secs(20),
        slice_server: Duration::from_secs(20),
        ..Config::default()
    }
}

pub fn vm(config: &Config) -> Vm {
    with_clock(config, Arc::new(SystemClock))
}

pub fn with_clock(config: &Config, clock: Arc<dyn Clock>) -> Vm {
    let name = ResourceName::parse("races").expect("name");
    Vm::new(&name, Side::Server, config, clock).expect("state")
}

/// Runs a script in a tick of its own.
pub fn run(vm: &Vm, number: u64, source: &str) -> Result<(), Box<ScriptError>> {
    let mut tick = TickBudget::new(number, Duration::from_secs(20));
    let outcome = vm.run(&mut tick, "server/main.lua", source)?;
    assert_eq!(outcome, Outcome::Finished);
    Ok(())
}

/// A clock that goes on when somebody looks, so that a busy machine changes nothing.
pub struct Looks {
    looks: AtomicI64,
    /// Microseconds from the first look to the second.
    first: i64,
    /// The same between the others.
    step: i64,
}

impl Looks {
    pub fn new(first: i64, step: i64) -> Arc<Self> {
        let looks = AtomicI64::new(0);
        Arc::new(Self { looks, first, step })
    }
}

impl Clock for Looks {
    fn monotonic_us(&self) -> MonotonicUs {
        match self.looks.fetch_add(1, Ordering::Relaxed) {
            0 => MonotonicUs(0),
            look => MonotonicUs(self.first + (look - 1) * self.step),
        }
    }

    fn unix_ms(&self) -> i64 {
        0
    }
}

/// What was logged while it was the subscriber of a thread: level, message, then the fields.
#[derive(Clone, Default)]
pub struct Lines(Arc<Mutex<Vec<String>>>);

impl Lines {
    pub fn taken(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().expect("lines"))
    }
}

struct Fields(String, String);

impl Visit for Fields {
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        match field.name() {
            "message" => self.0 = format!("{value:?}"),
            name => self.1.push_str(&format!(" {name}={value:?}")),
        }
    }
}

impl Subscriber for Lines {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        *metadata.level() <= Level::INFO
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn event(&self, event: &Event<'_>) {
        let mut fields = Fields(String::new(), String::new());
        event.record(&mut fields);
        let line = format!("{} {}{}", event.metadata().level(), fields.0, fields.1);
        self.0.lock().expect("lines").push(line);
    }
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

/// Has a subscriber in place before the first resource starts.
///
/// `tracing` remembers a line as unwanted when nobody listens at its first use, and the tests of a
/// file share a process: one without [`Lines`] could otherwise silence a line for the others.
pub fn listen() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = tracing::subscriber::set_global_default(Lines::default());
    });
}

/// The manifest of a resource that declares nothing.
pub fn manifest(name: &str) -> Manifest {
    declaring(name, "")
}

/// The same with more lines.
pub fn declaring(name: &str, more: &str) -> Manifest {
    listen();
    let text = format!("manifest_version = 1\nname = \"{name}\"\nversion = \"1.0.0\"\n{more}");
    Manifest::parse(&text).expect("a manifest")
}
