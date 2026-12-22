//! The entities of the other players in this game: where each one is shown, every frame.

use sixm_common::EntityId;
use sixm_game_api::{Entity, EntityHandle, Heading, Result, Vec3, World};
use sixm_proto::PedFlags;
use sixm_proto::control::EntityKind;
use sixm_sync::{EntityState, InterpolationBuffer, Received, Shown, Source, TickTime};

/// One entity another player simulates.
#[derive(Debug)]
struct Remote {
    entity: EntityId,
    kind: EntityKind,
    buffer: InterpolationBuffer,
    /// What it is in the game, once it is there.
    handle: Option<EntityHandle>,
    shown: Option<Shown>,
    /// The game refused the last move. Said once, not in every frame.
    is_refused: bool,
}

/// What one frame did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameMoves {
    /// Entities that have a state to show.
    pub shown: usize,
    /// Of those, the ones without news in time: they stand still or go on as they were.
    pub stalled: usize,
    /// Entities the game moved.
    pub moved: usize,
    /// Entities the game did not move, though it should have.
    pub refused: usize,
    /// The fewest states any entity had from the one before the moment shown to the newest. Two
    /// are needed to show it between them. `None` without an entity, or when all just appeared.
    pub depth: Option<usize>,
}

/// Shows the entities of the other players between the states the server sent (networking.md §9).
#[derive(Debug)]
pub struct RemoteEntities {
    tick_hz: u16,
    entities: Vec<Remote>,
}

impl RemoteEntities {
    /// Shows nobody yet.
    pub fn new(tick_hz: u16) -> Self {
        Self {
            tick_hz,
            entities: Vec::new(),
        }
    }

    /// Takes an entity the server announced. It is moved once [`bind`](Self::bind) says what it
    /// is in the game.
    pub fn announce(&mut self, entity: EntityId, kind: EntityKind) {
        self.remove(entity);
        self.entities.push(Remote {
            entity,
            kind,
            buffer: InterpolationBuffer::new(self.tick_hz),
            handle: None,
            shown: None,
            is_refused: false,
        });
    }

    /// Forgets an entity, and gives what it was in the game.
    pub fn remove(&mut self, entity: EntityId) -> Option<EntityHandle> {
        let index = self.entities.iter().position(|it| it.entity == entity)?;
        self.entities.swap_remove(index).handle
    }

    /// Says what an entity is in the game. `false` when it was not announced, or left since.
    pub fn bind(&mut self, entity: EntityId, handle: EntityHandle) -> bool {
        let Some(remote) = self.find(entity) else {
            return false;
        };
        remote.handle = Some(handle);
        remote.is_refused = false;
        true
    }

    /// Takes the states of a datagram. Entities that come back in an echo are simulated here, and
    /// not shown from what the server says.
    pub fn receive(&mut self, received: &Received<'_>) {
        for sent in received.records {
            let Some(remote) = self.find(sent.entity) else {
                continue;
            };
            if received.is_echo {
                remote.buffer.clear();
                remote.shown = None;
            } else {
                remote.buffer.push(received.tick, &sent.state);
            }
        }
    }

    /// Moves every entity to where it was at `at`. To be called once per frame.
    pub fn update(&mut self, world: &dyn World, at: TickTime) -> FrameMoves {
        let mut moves = self.sample(at);
        for remote in &mut self.entities {
            let (Some(shown), Some(handle)) = (remote.shown, remote.handle) else {
                continue;
            };
            match show(world, handle, &shown.state) {
                Ok(is_moved) => {
                    moves.moved += usize::from(is_moved);
                    remote.is_refused = false;
                }
                Err(error) => {
                    moves.refused += 1;
                    if !std::mem::replace(&mut remote.is_refused, true) {
                        let (entity, kind) = (remote.entity, remote.kind);
                        tracing::warn!(?entity, ?kind, %error, "the game does not move this");
                    }
                }
            }
        }
        moves
    }

    /// Finds where every entity was at `at`, without a game to show it in.
    pub fn sample(&mut self, at: TickTime) -> FrameMoves {
        let mut moves = FrameMoves::default();
        for remote in &mut self.entities {
            remote.shown = remote.buffer.sample(at);
            let Some(shown) = remote.shown else { continue };
            moves.shown += 1;
            moves.stalled += usize::from(shown.source.is_stalled());
            if shown.source != Source::Oldest {
                let depth = remote.buffer.depth(at);
                moves.depth = Some(moves.depth.map_or(depth, |least| least.min(depth)));
            }
        }
        moves
    }

    /// What the last frame showed, for the position log.
    pub fn shown(&self) -> impl Iterator<Item = (EntityId, Shown)> {
        let shown = |remote: &'_ Remote| Some((remote.entity, remote.shown?));
        self.entities.iter().filter_map(shown)
    }

    fn find(&mut self, entity: EntityId) -> Option<&mut Remote> {
        self.entities.iter_mut().find(|it| it.entity == entity)
    }
}

/// `false` when there was nothing to do: a ped in a vehicle goes where that goes.
fn show(world: &dyn World, handle: EntityHandle, state: &EntityState) -> Result<bool> {
    match state {
        EntityState::Ped(ped) if ped.flags.contains(PedFlags::ATTACHED) => Ok(false),
        EntityState::Ped(ped) => place(world.ped(handle)?, ped.position, ped.yaw),
        EntityState::Vehicle(vehicle) => place(
            world.vehicle(handle)?,
            vehicle.position,
            vehicle.rotation[0],
        ),
    }
}

fn place<E: Entity + ?Sized>(entity: &E, [x, y, z]: [f32; 3], yaw: f32) -> Result<bool> {
    entity.set_position(Vec3 { x, y, z })?;
    entity.set_heading(Heading(yaw.to_degrees()))?;
    Ok(true)
}
