//! One session on a server: what it announced, its time, and the entities of the others.

use std::sync::Arc;

use sixm_common::{EntityId, Tick};
use sixm_game_api::{ModelKey, World};
use sixm_proto::control::EntityKind;
use sixm_proto::state::SEAT_COUNT;
use sixm_proto::{ControlMessage, HandleTableError, Welcome};
use sixm_sync::{InterpolationClock, Rates, Replica, SnapshotConfig};
use sixm_telemetry::{Clock, MonotonicUs};

use crate::body::Cleanup;
use crate::entity::{Change, FrameMoves, RemoteEntities};

/// The server allows one report per second, and ends the session of a client that sends more.
const REPORT_EVERY_US: i64 = 1_000_000;

/// The server says which update of this client it had in a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Echoed {
    /// The tick of the server.
    pub tick: Tick,
    /// Low 16 bits of the input tick of the update.
    pub input: u16,
}

/// What a client keeps between two connections to a server. Make a new one for each `Welcome`.
#[derive(Debug)]
pub struct Session {
    replica: Replica,
    clock: InterpolationClock,
    remote: RemoteEntities,
    reported: Option<MonotonicUs>,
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
            reported: None,
        }
    }

    /// See [`RemoteEntities::time_with`].
    pub(crate) fn time_with(&mut self, stopwatch: Arc<dyn Clock>) {
        self.remote.time_with(stopwatch);
    }

    /// Ends the session. See [`RemoteEntities::end`].
    pub fn end(self) -> Cleanup {
        self.remote.end()
    }

    /// See [`RemoteEntities::allow_only`].
    pub fn allow_only(&mut self, models: impl IntoIterator<Item = ModelKey>) {
        self.remote.allow_only(models);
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
        self.remote.announce(entity, kind, model);
        Ok(())
    }

    /// Handles an `EntityExit`.
    pub fn exited(&mut self, entity: EntityId) {
        self.replica.exited(entity);
        self.remote.remove(entity);
    }

    /// See [`RemoteEntities::set_seat_offsets`].
    pub fn set_seat_offsets(&mut self, offsets: [[f32; 3]; SEAT_COUNT]) {
        self.remote.set_seat_offsets(offsets);
    }

    /// Handles an `OwnershipRevoked`. A ped is the one of the player: this side simulates no other.
    /// A vehicle goes back to where the server has it, and is shown from then on.
    pub fn revoked(&mut self, entity: EntityId) {
        self.remote.is_local(entity);
        let known = self.replica.get(entity).and_then(|known| known.state);
        self.remote.stop_driving(entity, known);
    }

    /// The player of this game drives `vehicle` from now on.
    pub fn drive(&mut self, vehicle: EntityId) {
        self.remote.drive(vehicle);
    }

    /// The player got out of the vehicle it drove. The server parks it.
    pub fn park(&mut self, vehicle: EntityId) {
        self.remote.stop_driving(vehicle, None);
    }

    /// Handles a `TimeSync` that arrived at `now`.
    pub fn time_sync(&mut self, server_tick: Tick, now: MonotonicUs) {
        self.clock.time_sync(server_tick, now.0);
    }

    /// Handles a datagram that arrived at `now`. One that names an entity whose announcement is
    /// still on its way cannot be read. Gives the tick the server was in, and of an echo what it
    /// acknowledges.
    pub fn receive(
        &mut self,
        datagram: &[u8],
        now: MonotonicUs,
    ) -> sixm_proto::Result<(Tick, Option<Echoed>)> {
        let received = self.replica.receive(datagram)?;
        let tick = received.tick;
        let echoed = received.input.map(|input| Echoed { tick, input });
        if received.is_echo() {
            self.clock.time_sync(received.tick, now.0);
        } else {
            self.clock.observe_arrival(received.tick, now.0);
        }
        self.remote.receive(&received);
        Ok((tick, echoed))
    }

    /// Shows the entities of the others at `now`, in `world` or, without one, nowhere. To be
    /// called once per frame.
    pub fn show(&mut self, world: Option<&dyn World>, now: MonotonicUs) -> FrameMoves {
        let at = self.clock.render_time(now.0);
        match world {
            Some(world) => self.remote.update(world, &self.replica, at, now),
            None => self.remote.sample(&self.replica, at),
        }
    }

    /// Takes what [`show`](Self::show) brought into the game, and what went since the last call.
    pub fn changes(&mut self) -> impl Iterator<Item = Change> + '_ {
        self.remote.changes()
    }

    /// The next message for the server, if there is one: about an entity that does not appear. The
    /// server leaves it out for a while.
    pub fn report(&mut self, now: MonotonicUs) -> Option<ControlMessage> {
        if (self.reported).is_some_and(|at| now.0 - at.0 < REPORT_EVERY_US) {
            return None;
        }
        let entity = self.remote.next_failed()?.bits();
        self.reported = Some(now);
        Some(ControlMessage::SpawnFailed { entity })
    }

    /// The next tick to simulate, see [`sixm_sync::TickClock::next`].
    pub fn next_tick(&mut self, now: MonotonicUs) -> Option<Tick> {
        self.clock.next_tick(now.0)
    }

    /// How far what is shown is behind what arrives.
    pub fn delay_ms(&self) -> f32 {
        self.clock.delay_ms()
    }

    /// Which time it is on the server.
    pub fn clock(&self) -> &InterpolationClock {
        &self.clock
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
