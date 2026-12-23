//! Splits the time of a tick into its steps, for the `perf` command.

use sixm_telemetry::metrics::{Histogram, PER_STEP_BOUNDS_US, Registry, names};
use sixm_telemetry::{Clock, MonotonicUs, SystemClock};

/// The steps, in the order in which a tick takes them.
#[derive(Clone, Copy)]
pub enum Step {
    Receive,
    Sessions,
    Scripts,
    Ownership,
    Interest,
    Messages,
    Snapshots,
    Rest,
}

/// Their metrics, in the same order.
const NAMES: [&str; 8] = [
    names::SERVER_STEP_RECEIVE_US,
    names::SERVER_STEP_SESSIONS_US,
    names::SERVER_STEP_SCRIPTS_US,
    names::SERVER_STEP_OWNERSHIP_US,
    names::SERVER_STEP_INTEREST_US,
    names::SERVER_STEP_MESSAGES_US,
    names::SERVER_STEP_SNAPSHOTS_US,
    names::SERVER_STEP_REST_US,
];

#[derive(Clone, Copy)]
pub struct StepCosts([Histogram; NAMES.len()]);

impl StepCosts {
    pub fn register(registry: &Registry) -> sixm_telemetry::Result<Self> {
        let [first, rest @ ..] = NAMES;
        let mut costs = [registry.histogram(first, PER_STEP_BOUNDS_US)?; NAMES.len()];
        for (cost, name) in costs[1..].iter_mut().zip(rest) {
            *cost = registry.histogram(name, PER_STEP_BOUNDS_US)?;
        }
        Ok(Self(costs))
    }

    /// To be called where a tick begins.
    pub fn begin(self) -> Steps {
        Steps {
            costs: self,
            since: SystemClock.monotonic_us(),
        }
    }
}

/// The steps of one tick. Each begins where the one before ended, so that they add up to all of it.
pub struct Steps {
    costs: StepCosts,
    since: MonotonicUs,
}

impl Steps {
    pub fn end(&mut self, step: Step) {
        let now = SystemClock.monotonic_us();
        let took = now.0 - self.since.0;
        self.costs.0[step as usize].record(took.unsigned_abs());
        self.since = now;
    }
}
