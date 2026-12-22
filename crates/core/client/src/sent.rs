//! What this client told the server in the last moments. The echo names an update by its input tick
//! only.

use std::collections::VecDeque;

use sixm_common::{EntityId, Tick};
use sixm_proto::control::Seat;
use sixm_sync::EntityState;
use sixm_telemetry::MonotonicUs;

/// Updates that wait for their echo: two seconds. One that takes longer is lost.
const WAITING: usize = 64;
/// When what is not an update yet was sent.
const NEVER: MonotonicUs = MonotonicUs(i64::MIN);

/// One state update.
#[derive(Clone, Debug)]
pub struct Sent {
    /// Low 16 bits of its input tick.
    pub input: u16,
    /// When it was sent.
    pub at: MonotonicUs,
    /// What it says of the entities this client simulates, and not of a ped that rides along: where
    /// that is, the driver knows.
    pub states: Vec<(EntityId, EntityState)>,
    /// The seat the player was in.
    pub seat: Option<Seat>,
}

/// The last updates, oldest first.
#[derive(Debug)]
pub struct SentUpdates(VecDeque<Sent>);

impl Default for SentUpdates {
    fn default() -> Self {
        let empty = || Sent {
            input: 0,
            at: NEVER,
            states: Vec::with_capacity(4),
            seat: None,
        };
        Self((0..WAITING).map(|_| empty()).collect())
    }
}

impl SentUpdates {
    /// Keeps an update in the place of the oldest.
    pub fn push(
        &mut self,
        input: Tick,
        at: MonotonicUs,
        states: &[(EntityId, EntityState)],
        seat: Option<Seat>,
    ) {
        // With the memory it has.
        let Some(mut sent) = self.0.pop_front() else {
            return;
        };
        sent.input = input.0 as u16;
        sent.at = at;
        sent.states.clear();
        sent.states.extend_from_slice(states);
        sent.seat = seat;
        self.0.push_back(sent);
    }

    /// The update of an input tick, if it is not too old.
    pub fn find(&self, input: u16) -> Option<&Sent> {
        let mut sent = self.0.iter().rev();
        sent.find(|sent| sent.input == input && sent.at != NEVER)
    }

    /// The newest update.
    pub fn newest(&self) -> Option<&Sent> {
        self.0.back().filter(|sent| sent.at != NEVER)
    }
}
