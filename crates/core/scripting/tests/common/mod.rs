//! What the tests of the Lua host share.
#![allow(dead_code, reason = "not every test binary wants all of it")]

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use sixm_resources::ResourceName;
use sixm_scripting::{Config, Outcome, ScriptError, TickBudget, Vm};
use sixm_security::capability::Side;
use sixm_telemetry::{Clock, MonotonicUs, SystemClock};

/// More time than a test takes: a debug build is slow.
pub fn roomy() -> Config {
    Config {
        cpu_deadline_server: Duration::from_secs(20),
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
