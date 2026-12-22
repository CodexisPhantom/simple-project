//! One simulation step of the server world (networking.md §4).

use sixm_common::{EntityId, Tick};

use crate::store::{StateClaim, World};

/// One validated update waiting for the next tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PendingUpdate {
    /// The entity to update.
    pub entity: EntityId,
    /// The fields to write.
    pub claim: StateClaim,
    /// The tick the sender simulated the state on.
    pub tick: Tick,
}

/// What one [`WorldTick::advance`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TickStats {
    /// The tick that was simulated.
    pub tick: Tick,
    /// Updates written to the world.
    pub applied: u32,
    /// Updates refused, for instance because their entity despawned while they were queued.
    pub refused: u32,
}

/// The world and the tick that drives it.
#[derive(Debug, Default)]
pub struct WorldTick {
    world: World,
}

impl WorldTick {
    /// Wraps a world, which may already hold the entities placed at startup.
    pub fn new(world: World) -> Self {
        Self { world }
    }

    /// The world as of the last tick.
    pub fn world(&self) -> &World {
        &self.world
    }

    /// The world, for the server's own changes between two ticks.
    pub fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }

    /// Runs one tick: moves the clock to `now`, then drains `inbound` into the world in order.
    ///
    /// `inbound` is an iterator because the queue belongs to `sixm-net`, which this crate must not
    /// know. An update that cannot be applied is counted and does not stop the others.
    pub fn advance(
        &mut self,
        now: Tick,
        inbound: impl IntoIterator<Item = PendingUpdate>,
    ) -> TickStats {
        self.world.set_now(now);
        let mut stats = TickStats {
            tick: now,
            applied: 0,
            refused: 0,
        };
        for update in inbound {
            match self.world.apply(update.entity, &update.claim, update.tick) {
                Ok(_) => stats.applied += 1,
                Err(_) => stats.refused += 1,
            }
        }
        stats
    }
}
