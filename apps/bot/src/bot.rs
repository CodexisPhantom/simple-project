//! One player without a game: what it hears, and what it says each tick. It knows no socket.

use std::sync::Arc;
use std::time::Duration;

use sixm_client_core::{Change, OwnerLog, Session};
use sixm_common::{EntityId, Tick};
use sixm_game_api::fake::{Controls, FakeGame, SPRINT_SPEED};
use sixm_game_api::{Game, ModelKey, PlayerState, Vec3};
use sixm_proto::control::EntityKind;
use sixm_proto::update::InputFrame;
use sixm_proto::{ControlMessage, MovementState, PedState, Welcome};
use sixm_sync::EntityState;
use sixm_telemetry::position_log::EventKind;
use sixm_telemetry::{Clock, MonotonicUs};
use sixm_world::WorldDigest;

use crate::report::{Counts, PositionLogs};
use crate::scenario::Scenario;

/// Fastest that is still a walk or a run, in m/s, well inside what the server allows for them
/// (networking.md §7.3).
const WALK_SPEED: f32 = 2.0;
const RUN_SPEED: f32 = 5.0;

/// The ped of the bot.
struct Avatar {
    entity: EntityId,
    game: FakeGame,
    /// The newest state the server has, for what the fake game does not know.
    known: PedState,
    /// Whether this side simulates it. The server takes it back from a player that is silent.
    is_own: bool,
}

/// Where the ped appeared, and where it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trail {
    pub start: [f32; 3],
    pub end: [f32; 3],
}

/// A player that was admitted.
pub struct Bot {
    clock: Arc<dyn Clock>,
    session: u32,
    scenario: Scenario,
    started_us: i64,
    client: Session,
    avatar: Option<Avatar>,
    /// The entity the server last took back.
    taken_back: Option<EntityId>,
    trail: Option<Trail>,
    /// The newest tick that was simulated.
    ticked: Option<Tick>,
    /// Whether the last frame had an entity without news in time.
    is_stalled: bool,
    logs: PositionLogs,
    pub counts: Counts,
}

impl Bot {
    /// Starts at the moment `welcome` arrives.
    pub fn new(
        welcome: &Welcome,
        scenario: Scenario,
        logs: PositionLogs,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let now = clock.monotonic_us();
        Self {
            session: welcome.session,
            scenario,
            started_us: now.0,
            client: Session::new(welcome, now),
            avatar: None,
            taken_back: None,
            trail: None,
            ticked: None,
            is_stalled: false,
            logs,
            counts: Counts::default(),
            clock,
        }
    }

    /// Handles a message of the control stream.
    pub fn hear(&mut self, message: ControlMessage) {
        match message {
            ControlMessage::EntitySpawned {
                entity,
                kind,
                model,
            } => {
                let entity = EntityId::from_bits(entity);
                if let Err(error) = self.client.spawned(entity, kind, model) {
                    tracing::error!(?entity, %error, "entity not taken");
                }
            }
            ControlMessage::EntityExit { entity } => {
                self.client.exited(EntityId::from_bits(entity));
            }
            ControlMessage::PlayerJoined { session, name } => {
                self.counts.players_joined += 1;
                tracing::info!(session, name, "PlayerJoined");
            }
            ControlMessage::PlayerLeft { session, reason } => {
                self.counts.players_left += 1;
                tracing::info!(session, ?reason, "PlayerLeft");
            }
            ControlMessage::OwnershipRevoked { entity, reason } => {
                self.counts.take_backs += 1;
                self.taken_back = Some(EntityId::from_bits(entity));
                self.client.revoked(EntityId::from_bits(entity));
                tracing::warn!(entity, ?reason, "OwnershipRevoked");
            }
            ControlMessage::TimeSync { server_tick, .. } => {
                self.counts.time_syncs += 1;
                let now = self.clock.monotonic_us();
                self.client.time_sync(Tick(server_tick), now);
            }
            other => tracing::debug!(message = ?other, "not used by a bot"),
        }
    }

    /// Handles a datagram of the server.
    pub fn receive(&mut self, datagram: &[u8]) {
        self.counts.datagrams_in += 1;
        self.counts.bytes_in += datagram.len() as u64;
        // One that names an entity whose announcement is on its way cannot be read yet.
        let now = self.clock.monotonic_us();
        match self.client.receive(datagram, now) {
            Ok(echo) => {
                if let (Some(log), Some(echo)) = (&mut self.logs.owner, echo) {
                    log.echoed(echo, now);
                }
            }
            Err(_) => self.counts.unreadable += 1,
        }
        let remote = self.client.replica().remote().count();
        if remote != self.counts.remote {
            self.counts.remote = remote;
            tracing::info!(entities = remote, "remote entities");
        }
        self.counts.most_remote = self.counts.most_remote.max(remote);
    }

    /// Simulates one tick, and writes the state update to send for it. `None` when there is
    /// nothing to say: before the ped is there, or when this side has to wait for the server.
    pub fn tick<'b>(&mut self, buffer: &'b mut [u8]) -> Option<&'b [u8]> {
        let now = self.clock.monotonic_us();
        self.counts.ticks += 1;
        self.look(now);
        let tick = self.client.next_tick(now)?;
        self.ticked = Some(tick);
        self.find_avatar(tick);
        let avatar = self.avatar.as_mut()?;
        let elapsed = u64::try_from(now.0 - self.started_us).unwrap_or(0);
        let elapsed = Duration::from_micros(elapsed);
        let controls = if avatar.is_own {
            self.scenario.controls(self.session, elapsed)
        } else {
            // It stands where the server has it. Saying so is how it comes back (networking.md
            // §7.4).
            place(&avatar.game, avatar.known.position);
            Controls::default()
        };
        avatar.game.steer(controls);
        avatar.game.advance();
        let player = avatar.game.player().and_then(|player| player.state());
        let state = ped_state(&player.ok()?, &avatar.known);
        let start = self.trail.map_or(state.position, |trail| trail.start);
        self.trail = Some(Trail {
            start,
            end: state.position,
        });

        let input = InputFrame {
            move_axis: controls.move_axis,
            camera: [state.yaw, 0.0],
            buttons: 0,
            tick,
        };
        let owned = [(avatar.entity, EntityState::Ped(state))];
        if let Some(log) = self.logs.owner.as_mut().filter(|_| avatar.is_own) {
            log.sent(tick, now, &owned);
        }
        match self
            .client
            .replica()
            .write_update(buffer, tick, input, &owned)
        {
            Ok(update) => Some(update),
            Err(error) => {
                tracing::error!(%error, "state update not written");
                None
            }
        }
    }

    /// Shows the others in the game, as a client does in each frame. The game begins with the ped of
    /// the bot.
    fn look(&mut self, now: MonotonicUs) {
        let game = self.avatar.as_ref().map(|avatar| avatar.game.world());
        let moves = self.client.show(game, now);
        if let Some(log) = &mut self.logs.observer {
            let rtt = self.logs.owner.as_ref().and_then(OwnerLog::rtt_us);
            log.frame(&self.client, now, rtt);
        }
        let server_tick = self.client.clock().server_time(now.0).tick;
        for change in self.client.changes() {
            if let Some(log) = &self.logs.observer {
                log.change(server_tick, change);
            }
            match change {
                Change::Appeared { entity, after_us } => {
                    tracing::info!(?entity, after_us, "an entity appeared");
                }
                Change::Vanished(entity) => tracing::info!(?entity, "an entity vanished"),
            }
        }
        if let Some(message) = self.client.report(now) {
            // The fake game has every model and room for all: this is a bug.
            tracing::error!(?message, "an entity does not appear");
        }
        let was_stalled = std::mem::replace(&mut self.is_stalled, moves.stalled > 0);
        if self.is_stalled && !was_stalled {
            tracing::warn!(entities = moves.stalled, "stall: no news in time");
        }
        self.counts.stalled += moves.stalled as u64;
        let least = self.counts.least_depth.into_iter().chain(moves.depth).min();
        self.counts.least_depth = least;
    }

    /// The newest tick that was simulated.
    pub fn ticked(&self) -> Option<Tick> {
        self.ticked
    }

    /// Where the ped was, if there was one.
    pub fn trail(&self) -> Option<Trail> {
        self.trail
    }

    /// A hash of the world as this side shows it.
    pub fn digest(&self) -> WorldDigest {
        let own = self.client.replica().own();
        let own = own.filter_map(|known| Some((known.entity, known.state?.1)));
        let remote = self.client.remote().shown();
        let mut entities: Vec<_> = own
            .chain(remote.map(|(entity, shown)| (entity, shown.state)))
            .map(|(entity, state)| {
                let (position, heading, velocity) = match state {
                    // The way a ped faces is hashed as its heading.
                    EntityState::Ped(ped) => (ped.position, ped.yaw, [ped.speed, 0.0, 0.0]),
                    EntityState::Vehicle(vehicle) => {
                        (vehicle.position, vehicle.rotation[0], vehicle.velocity)
                    }
                };
                (entity, position, heading, velocity)
            })
            .collect();
        entities.sort_unstable_by_key(|(entity, ..)| entity.index());
        WorldDigest::new(self.ticked.unwrap_or(Tick(0)), entities)
    }

    /// Ends the position log.
    pub fn finish(self) -> (Counts, sixm_telemetry::Result<()>) {
        let mut counts = self.counts;
        let finished = self.logs.finish().map(|stats| counts.log = stats);
        (counts, finished)
    }

    /// Follows who simulates the ped, which the echo says.
    fn find_avatar(&mut self, tick: Tick) {
        let replica = self.client.replica();
        let own = replica.own().find(|known| known.kind == EntityKind::Ped);
        let own = own.map(|known| known.entity);
        // A slow connection may lose the ped before the first echo of it arrives.
        let entity = self.avatar.as_ref().map(|avatar| avatar.entity);
        let entity = entity.or(own).or(self.taken_back);
        let known = entity.and_then(|entity| replica.get(entity));
        let Some((known, EntityState::Ped(state))) =
            known.and_then(|known| Some((known, known.state?.1)))
        else {
            return;
        };
        let entity = known.entity;
        let is_own = own == Some(entity);
        let event = match &mut self.avatar {
            None => {
                let position = vec3(state.position);
                let model = ModelKey(known.model);
                self.avatar = Some(Avatar {
                    entity,
                    game: FakeGame::new(Arc::clone(&self.clock), model, position),
                    known: state,
                    is_own,
                });
                tracing::info!(?entity, tick = tick.0, "the ped is there");
                Some(EventKind::OwnSpawnDone)
            }
            Some(avatar) => {
                avatar.known = state;
                match (std::mem::replace(&mut avatar.is_own, is_own), is_own) {
                    (false, true) => Some(EventKind::OwnershipGained),
                    (true, false) => Some(EventKind::OwnershipLost),
                    _ => None,
                }
            }
        };
        if let (Some(log), Some(event)) = (&self.logs.owner, event) {
            log.event(tick, entity, event);
        }
    }
}

fn place(game: &FakeGame, position: [f32; 3]) {
    let ped = game.player().and_then(|player| player.ped());
    let placed = ped
        .and_then(|ped| game.world().ped(ped))
        .and_then(|ped| ped.set_position(vec3(position)));
    if let Err(error) = placed {
        tracing::error!(%error, "the ped cannot be moved");
    }
}

fn vec3([x, y, z]: [f32; 3]) -> Vec3 {
    Vec3 { x, y, z }
}

/// The local player as it goes over the wire.
fn ped_state(player: &PlayerState, known: &PedState) -> PedState {
    let speed = player.movement.0 * SPRINT_SPEED;
    PedState {
        position: [player.position.x, player.position.y, player.position.z],
        yaw: player.heading.0.to_radians(),
        movement: match speed {
            0.0 => MovementState::Idle,
            speed if speed <= WALK_SPEED => MovementState::Walk,
            speed if speed <= RUN_SPEED => MovementState::Run,
            _ => MovementState::Sprint,
        },
        speed,
        ..*known
    }
}

#[cfg(test)]
#[path = "bot/tests.rs"]
mod tests;
