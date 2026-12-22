//! The ped of this player: who simulates it, what the game says of it, and whether the server agrees.

use sixm_common::EntityId;
use sixm_game_api::{Game, ModelKey, PlayerState, Result, Vec3};
use sixm_proto::control::EntityKind;
use sixm_proto::{MovementState, PedFlags, PedState};
use sixm_sync::{EntityState, Known, Replica};
use sixm_telemetry::position_log::EventKind;

use crate::sent::SentUpdates;
use crate::session::Echoed;

/// Fastest that is still a walk or a run, in m/s, well inside what the server allows for them
/// (networking.md §7.3).
const WALK_SPEED: f32 = 2.0;
const RUN_SPEED: f32 = 5.0;
/// How far the server may have the ped from where it was, in metres. The wire rounds to 1 cm.
const TOLERANCE: f32 = 0.1;

/// The ped of this player, as the server announced it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OwnPed {
    /// Its id.
    pub entity: EntityId,
    /// Its model.
    pub model: ModelKey,
    /// The newest state the server has.
    pub known: PedState,
    /// Whether this side simulates it. The server takes it back from a player that is silent.
    pub is_own: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Local {
    ped: Option<OwnPed>,
    /// The entity the server last took back.
    taken_back: Option<EntityId>,
    pub sent: SentUpdates,
    /// The newest input that was sent before the last correction.
    settled: Option<u16>,
    /// By how much the ped has to move.
    correction: Option<Vec3>,
}

impl Local {
    pub fn ped(&self) -> Option<&OwnPed> {
        self.ped.as_ref()
    }

    pub fn taken_back(&mut self, entity: EntityId) {
        self.taken_back = Some(entity);
    }

    /// Follows who simulates the ped, which the echo says.
    pub fn follow(&mut self, replica: &Replica) -> Option<(EntityId, EventKind)> {
        let own = replica.own().find(|known| known.kind == EntityKind::Ped);
        let own = own.map(|known| known.entity);
        // A slow connection may lose the ped before the first echo of it arrives.
        let entity = self.ped.map(|ped| ped.entity).or(own).or(self.taken_back)?;
        let known = replica.get(entity)?;
        let Some((_, EntityState::Ped(state))) = known.state else {
            return None;
        };
        let is_own = own == Some(entity);
        let before = self.ped.replace(OwnPed {
            entity,
            model: ModelKey(known.model),
            known: state,
            is_own,
        });
        let event = match (before.map(|ped| ped.is_own), is_own) {
            (None, _) => EventKind::OwnSpawnDone,
            (Some(false), true) => EventKind::OwnershipGained,
            (Some(true), false) => EventKind::OwnershipLost,
            _ => return None,
        };
        Some((entity, event))
    }

    /// Compares what the server has with what this side said in the update it had by then.
    ///
    /// They differ when the server refused an update, or put the ped somewhere else. One correction
    /// settles all that was sent before it: those updates come from the wrong place, and their
    /// echoes would ask for the same again.
    pub fn reconcile(&mut self, echo: Echoed, replica: &Replica) {
        let is_settled = |settled: u16| echo.input.wrapping_sub(settled).cast_signed() <= 0;
        let Some(ped) = self.ped.filter(|ped| ped.is_own) else {
            return;
        };
        if self.settled.is_some_and(is_settled) || ped.known.flags.contains(PedFlags::ATTACHED) {
            return;
        }
        let known = replica
            .get(ped.entity)
            .and_then(|known: &Known| known.state);
        let Some((_, EntityState::Ped(server))) = known.filter(|(tick, _)| *tick == echo.tick)
        else {
            return;
        };
        let sent = self.sent.find(echo.input);
        let said = sent.and_then(|sent| sent.states.iter().find(|(it, _)| *it == ped.entity));
        let Some((_, EntityState::Ped(said))) = said else {
            return;
        };
        let [x, y, z] = std::array::from_fn(|axis| server.position[axis] - said.position[axis]);
        if x.hypot(y).hypot(z) > TOLERANCE {
            self.correction = Some(Vec3 { x, y, z });
            self.settled = self.sent.newest().map(|sent| sent.input);
        }
    }

    /// Moves the ped to where the server wants it, and gives how far that was in metres.
    pub fn correct(&mut self, game: &dyn Game) -> Option<f32> {
        let by = self.correction.take()?;
        let metres = by.x.hypot(by.y).hypot(by.z);
        tracing::warn!(metres, "the server has the ped somewhere else");
        let moved = place(game, |at| Vec3 {
            x: at.x + by.x,
            y: at.y + by.y,
            z: at.z + by.z,
        });
        // The next echo asks again.
        moved.inspect_err(refused).ok().map(|()| metres)
    }

    /// The state of the ped for the server. A ped that this side does not simulate stands where the
    /// server has it: saying so is how it comes back (networking.md §7.4).
    pub fn state(&self, game: &dyn Game) -> Option<(OwnPed, PedState)> {
        let ped = self.ped?;
        if !ped.is_own {
            let [x, y, z] = ped.known.position;
            let placed = place(game, |_| Vec3 { x, y, z });
            placed.inspect_err(refused).ok()?;
        }
        let player = game.player().and_then(|player| player.state()).ok()?;
        Some((ped, ped_state(&player, &ped.known)))
    }
}

fn refused(error: &sixm_game_api::Error) {
    tracing::error!(%error, "the own ped cannot be moved");
}

/// Moves the ped of the player.
fn place(game: &dyn Game, to: impl FnOnce(Vec3) -> Vec3) -> Result<()> {
    let ped = game.world().ped(game.player()?.ped()?)?;
    ped.set_position(to(ped.position()?))
}

/// The local player as it goes over the wire. What the game does not say stays as the server has it.
fn ped_state(player: &PlayerState, known: &PedState) -> PedState {
    let Vec3 { x, y, z } = player.velocity;
    let speed = x.hypot(y).hypot(z);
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
