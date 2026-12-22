//! The entities of the other players in this game: that each one is there, and where, every frame.

use std::collections::VecDeque;

use sixm_common::{EntityId, Tick};
use sixm_game_api::{Entity, EntityHandle, Heading, ModelKey, Result, Vec3, World};
use sixm_proto::PedFlags;
use sixm_proto::control::EntityKind;
use sixm_sync::{EntityState, InterpolationBuffer, Received, Shown, Source, TickTime};
use sixm_telemetry::MonotonicUs;

use crate::body::{Body, Stage, Step};

/// An entity no datagram had for this long is not there any more, whatever became of its
/// `EntityExit`: 60 snapshots (networking.md §8).
const UNSEEN_S: u32 = 3;

/// One entity another player simulates.
#[derive(Debug)]
struct Remote {
    entity: EntityId,
    kind: EntityKind,
    model: ModelKey,
    buffer: InterpolationBuffer,
    body: Body,
    /// The newest tick a datagram had it in.
    seen: Tick,
    shown: Option<Shown>,
    /// The game refused the last move. Said once, not in every frame.
    is_refused: bool,
}

/// An entity that came into the game, or went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// It is visible now.
    Appeared {
        /// Its id on the server.
        entity: EntityId,
        /// How long the game took to make it, in µs.
        after_us: i64,
    },
    /// It is not visible any more.
    Vanished(EntityId),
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

/// Brings the entities of the other players into the game, and shows them between the states the
/// server sent (networking.md §9).
#[derive(Debug)]
pub struct RemoteEntities {
    tick_hz: u16,
    /// What this build of the game has. `None` when it is not known.
    models: Option<Vec<ModelKey>>,
    entities: Vec<Remote>,
    stage: Stage,
    /// The newest tick of any datagram.
    newest: Tick,
    /// Entities that do not appear, for the server.
    failed: VecDeque<EntityId>,
    changes: Vec<Change>,
}

impl RemoteEntities {
    /// Shows nobody yet.
    pub fn new(tick_hz: u16) -> Self {
        Self {
            tick_hz,
            models: None,
            entities: Vec::new(),
            stage: Stage::default(),
            newest: Tick(0),
            failed: VecDeque::new(),
            changes: Vec::new(),
        }
    }

    /// Never asks the game for a model that is not one of `models`: those of the build data.
    pub fn allow_only(&mut self, models: impl IntoIterator<Item = ModelKey>) {
        self.models = Some(models.into_iter().collect());
    }

    /// Takes an entity the server announced. It appears in the game once a datagram says where.
    pub fn announce(&mut self, entity: EntityId, kind: EntityKind, model: u64) {
        self.remove(entity);
        let model = ModelKey(model);
        let models = self.models.as_ref();
        let is_known = models.is_none_or(|models| models.contains(&model));
        if !is_known {
            // No substitute: a wrong car is worse than none.
            tracing::warn!(?entity, ?model, "not a model of this build");
            self.failed.push_back(entity);
        }
        self.entities.push(Remote {
            entity,
            kind,
            model,
            buffer: InterpolationBuffer::new(self.tick_hz),
            body: if is_known {
                Body::Absent { failures: 0 }
            } else {
                Body::Failed
            },
            seen: self.newest,
            shown: None,
            is_refused: false,
        });
    }

    /// Forgets an entity, and takes it out of the game in the next frame. `false` when it was not
    /// announced.
    pub fn remove(&mut self, entity: EntityId) -> bool {
        let Some(index) = self.entities.iter().position(|it| it.entity == entity) else {
            return false;
        };
        let remote = self.entities.swap_remove(index);
        self.failed.retain(|other| *other != entity);
        if let Body::There(_) = remote.body {
            self.changes.push(Change::Vanished(entity));
        }
        self.stage.dismiss(remote.body);
        true
    }

    /// Says that this is the ped of the player of this game: it is there without a spawn. An echo
    /// says so too, but the server may take the ped back before one arrives.
    pub fn is_local(&mut self, entity: EntityId) {
        if let Some(remote) = self.find(entity)
            && remote.kind == EntityKind::Ped
            && matches!(remote.body, Body::Absent { .. })
        {
            remote.body = Body::Local;
        }
    }

    /// Takes the states of a datagram. Entities that come back in an echo are simulated here, and
    /// not shown from what the server says.
    pub fn receive(&mut self, received: &Received<'_>) {
        self.newest = self.newest.max(received.tick);
        for sent in received.records {
            if received.is_echo() {
                self.is_local(sent.entity);
            }
            let Some(remote) = self.find(sent.entity) else {
                continue;
            };
            remote.seen = remote.seen.max(received.tick);
            if received.is_echo() {
                remote.buffer.clear();
                remote.shown = None;
            } else {
                remote.buffer.push(received.tick, &sent.state);
            }
        }
    }

    /// Moves every entity to where it was at `at`, and lets the ones that are not in the game yet
    /// come. To be called once per frame.
    pub fn update(&mut self, world: &dyn World, at: TickTime, now: MonotonicUs) -> FrameMoves {
        self.drop_unseen();
        let mut moves = self.sample(at);
        let is_coming = |remote: &&Remote| matches!(remote.body, Body::Coming { .. });
        let in_flight = self.entities.iter().filter(is_coming).count();
        self.stage.begin(world, in_flight);
        for remote in &mut self.entities {
            let Some(Shown { state, .. }) = remote.shown else {
                continue;
            };
            let entity = remote.entity;
            let step = self
                .stage
                .step(world, &mut remote.body, remote.model, &state, now);
            match step {
                Step::Same => {}
                Step::Appeared { after_us } => {
                    self.changes.push(Change::Appeared { entity, after_us });
                }
                Step::Failed => self.failed.push_back(entity),
            }
            let Body::There(handle) = remote.body else {
                continue;
            };
            match show(world, handle, &state) {
                Ok(is_moved) => {
                    moves.moved += usize::from(is_moved);
                    remote.is_refused = false;
                }
                Err(error) => {
                    moves.refused += 1;
                    if !std::mem::replace(&mut remote.is_refused, true) {
                        let kind = remote.kind;
                        tracing::warn!(?entity, ?kind, %error, "the game does not move this");
                    }
                }
            }
        }
        moves
    }

    /// Takes the entities out of the game that no datagram had for a while. The announcement
    /// still stands: one that is seen again comes back.
    fn drop_unseen(&mut self) {
        let limit = UNSEEN_S * u32::from(self.tick_hz);
        for remote in &mut self.entities {
            if self.newest.0.saturating_sub(remote.seen.0) <= limit {
                continue;
            }
            remote.buffer.clear();
            if matches!(remote.body, Body::Coming { .. } | Body::There(_)) {
                let entity = remote.entity;
                tracing::warn!(?entity, "not seen any more, and no word that it left");
                if let Body::There(_) = remote.body {
                    self.changes.push(Change::Vanished(entity));
                }
                self.stage.dismiss(remote.body);
                remote.body = Body::Absent { failures: 0 };
            }
        }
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

    /// Like [`shown`](Self::shown), of those a player sees: the ones that are in the game.
    pub fn visible(&self) -> impl Iterator<Item = (EntityId, Shown)> {
        let is_there = |remote: &&Remote| matches!(remote.body, Body::There(_));
        let shown = |remote: &'_ Remote| Some((remote.entity, remote.shown?));
        self.entities.iter().filter(is_there).filter_map(shown)
    }

    /// What an entity is in the game. `None` while it is not there.
    pub fn handle(&self, entity: EntityId) -> Option<EntityHandle> {
        let remote = self.entities.iter().find(|it| it.entity == entity)?;
        match remote.body {
            Body::There(handle) => Some(handle),
            _ => None,
        }
    }

    /// Takes what came into the game and what went, since the last call.
    pub fn changes(&mut self) -> impl Iterator<Item = Change> + '_ {
        self.changes.drain(..)
    }

    /// Takes the next entity the server has to be told of that does not appear.
    pub fn next_failed(&mut self) -> Option<EntityId> {
        self.failed.pop_front()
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
