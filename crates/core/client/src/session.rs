//! One session on a server: what it announced, its time, and the entities of the others.

use sixm_common::{EntityId, Tick};
use sixm_game_api::{EntityHandle, World};
use sixm_proto::control::EntityKind;
use sixm_proto::{HandleTableError, Welcome};
use sixm_sync::{InterpolationClock, Rates, Replica, SnapshotConfig};
use sixm_telemetry::MonotonicUs;

use crate::entity::{FrameMoves, RemoteEntities};

/// What a client keeps between two connections to a server. Make a new one for each `Welcome`.
#[derive(Debug)]
pub struct Session {
    replica: Replica,
    clock: InterpolationClock,
    remote: RemoteEntities,
}

impl Session {
    /// Starts at the moment `welcome` arrived.
    pub fn new(welcome: &Welcome, now: MonotonicUs) -> Self {
        let config = SnapshotConfig {
            n_ped: usize::from(welcome.n_ped),
            n_vehicle: usize::from(welcome.n_vehicle),
            ..SnapshotConfig::default()
        };
        let rates = Rates {
            tick_hz: welcome.tick_hz,
            snapshot_hz: welcome.snapshot_hz,
            interp_delay_ms: welcome.interp_delay_ms,
        };
        Self {
            replica: Replica::new(&config),
            clock: InterpolationClock::new(&rates, Tick(welcome.server_tick), now.0),
            remote: RemoteEntities::new(welcome.tick_hz),
        }
    }

    /// Handles an `EntitySpawned`. These and [`exited`](Self::exited) have to come in the order
    /// of the control stream.
    pub fn spawned(
        &mut self,
        entity: EntityId,
        kind: EntityKind,
        model: u64,
    ) -> Result<(), HandleTableError> {
        self.replica.spawned(entity, kind, model)?;
        self.remote.announce(entity, kind);
        Ok(())
    }

    /// Handles an `EntityExit`, and gives what the entity was in the game.
    pub fn exited(&mut self, entity: EntityId) -> Option<EntityHandle> {
        self.replica.exited(entity);
        self.remote.remove(entity)
    }

    /// Handles a `TimeSync` that arrived at `now`.
    pub fn time_sync(&mut self, server_tick: Tick, now: MonotonicUs) {
        self.clock.time_sync(server_tick, now.0);
    }

    /// Handles a datagram that arrived at `now`. One that names an entity whose announcement is
    /// still on its way cannot be read.
    pub fn receive(&mut self, datagram: &[u8], now: MonotonicUs) -> sixm_proto::Result<()> {
        let received = self.replica.receive(datagram)?;
        if received.is_echo {
            self.clock.time_sync(received.tick, now.0);
        } else {
            self.clock.observe_arrival(received.tick, now.0);
        }
        self.remote.receive(&received);
        Ok(())
    }

    /// Says what an entity is in the game, see [`RemoteEntities::bind`].
    pub fn bind(&mut self, entity: EntityId, handle: EntityHandle) -> bool {
        self.remote.bind(entity, handle)
    }

    /// Shows the entities of the others at `now`, in `world` or, without one, nowhere. To be
    /// called once per frame.
    pub fn show(&mut self, world: Option<&dyn World>, now: MonotonicUs) -> FrameMoves {
        let at = self.clock.render_time(now.0);
        match world {
            Some(world) => self.remote.update(world, at),
            None => self.remote.sample(at),
        }
    }

    /// The next tick to simulate, see [`sixm_sync::TickClock::next`].
    pub fn next_tick(&mut self, now: MonotonicUs) -> Option<Tick> {
        self.clock.next_tick(now.0)
    }

    /// How far what is shown is behind what arrives.
    pub fn delay_ms(&self) -> f32 {
        self.clock.delay_ms()
    }

    /// What is known of the world of the server.
    pub fn replica(&self) -> &Replica {
        &self.replica
    }

    /// The entities of the others, and what the last frame showed of them.
    pub fn remote(&self) -> &RemoteEntities {
        &self.remote
    }
}
