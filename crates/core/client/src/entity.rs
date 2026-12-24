//! The entities of the other players in this game: that each one is there, and where, every frame.

use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;

use sixm_common::{EntityId, Tick};
use sixm_game_api::{Entity, EntityHandle, Error, Heading, ModelKey, Result, Vec3, World};
use sixm_proto::control::{EntityKind, Seat};
use sixm_proto::state::SEAT_COUNT;
use sixm_proto::{Occupancy, PedFlags};
use sixm_sync::{
    EntityState, InterpolationBuffer, Received, Replica, Shown, Source, TickTime, seat_position,
};
use sixm_telemetry::{Clock, MonotonicUs};

use crate::body::{Body, Cleanup, Stage, Step};
use crate::ownership::{SEATS, seat_in_game};

/// An entity no datagram had for this long is not there any more, whatever became of its
/// `EntityExit`: 60 snapshots (networking.md §8).
const UNSEEN_S: u32 = 3;

/// An entity the game removes comes back at once the first time. After that it waits this long,
/// and twice as long each further time, so that one the game does not keep is not spawned again in
/// every frame.
const FIRST_WAIT_US: i64 = 1_000_000;
/// How often that wait doubles: up to 32 s.
const DOUBLINGS: u8 = 5;
/// One that stayed this long before the game removed it starts over.
const SETTLED_US: i64 = 60_000_000;

/// The game is given a position and heading again only when they change, and every this many
/// frames whether they did or not, because it may move an entity by itself. The entities take
/// turns, so that not all come in the same frame.
const REWRITE_EVERY: u32 = 8;

/// A position, and a yaw in radians.
type Pose = ([f32; 3], f32);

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
    /// What the game was last given. `None` when it is to be given again.
    written: Option<Pose>,
    /// The game refused the last move. Said once, not in every frame.
    is_refused: bool,
    /// The player of this game drives it: whatever a snapshot says of it is from before.
    is_driven_here: bool,
    /// Who sits in it.
    occupancy: Occupancy,
    /// The vehicle it sits in.
    seat: Option<(EntityId, Seat)>,
    /// Where the game was told to put it.
    put_in: Option<(EntityHandle, Seat)>,
    /// When it last appeared in the game.
    appeared: MonotonicUs,
    /// How often in a row the game removed it.
    losses: u8,
    /// Not to be spawned before this.
    back_at: MonotonicUs,
}

impl Remote {
    /// The game moves it, and not what the server says. One that is not in the game yet still needs
    /// a place to appear in.
    fn leave_to_game(&mut self) {
        if !matches!(self.body, Body::Absent { .. } | Body::Coming { .. }) {
            self.buffer.clear();
            self.shown = None;
            self.written = None;
        }
    }

    /// The game removed it by itself. It is spawned again, after a while if that happens often.
    fn lose(&mut self, now: MonotonicUs) {
        if now.0 - self.appeared.0 >= SETTLED_US {
            self.losses = 0;
        }
        if let Some(doublings) = self.losses.checked_sub(1) {
            self.back_at = MonotonicUs(now.0 + (FIRST_WAIT_US << doublings.min(DOUBLINGS)));
        }
        self.losses = self.losses.saturating_add(1);
        self.body = Body::Absent { failures: 0 };
        self.put_in = None;
        let (entity, kind) = (self.entity, self.kind);
        tracing::warn!(
            ?entity,
            ?kind,
            "the game removed this, and it is spawned again"
        );
    }

    fn is_attached(&self) -> bool {
        let state = self.shown.map(|shown| shown.state);
        matches!(state, Some(EntityState::Ped(ped)) if ped.flags.contains(PedFlags::ATTACHED))
    }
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
    /// Entities the game was given a position or a heading for.
    pub moved: usize,
    /// Entities the game did not move, though it should have.
    pub refused: usize,
    /// The fewest states any entity had from the one before the moment shown to the newest. Two
    /// are needed to show it between them. `None` without an entity, or when all just appeared.
    pub depth: Option<usize>,
    /// Calls of the game that showed them: one that looks an entity up, and one for each position
    /// or heading written.
    pub calls: usize,
    /// How long those took, in µs. Zero without a stopwatch.
    pub write_us: u32,
}

/// Times the writes of a frame. A [`Clock`] says nothing about itself.
struct Stopwatch(Arc<dyn Clock>);

impl fmt::Debug for Stopwatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Stopwatch")
    }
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
    /// Where the seats of a vehicle are.
    seat_offsets: [[f32; 3]; SEAT_COUNT],
    /// Where the ped of the player is, by the newest echo.
    viewer: Option<[f32; 3]>,
    /// Those that wait to be spawned: how far from the player, squared, and their place in
    /// `entities`. Kept to use the room again.
    waiting: Vec<(f32, usize)>,
    /// Counts the frames, for the turns of [`REWRITE_EVERY`].
    frames: u32,
    stopwatch: Option<Stopwatch>,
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
            seat_offsets: [[0.0; 3]; SEAT_COUNT],
            viewer: None,
            waiting: Vec::new(),
            frames: 0,
            stopwatch: None,
        }
    }

    /// Times the writes of each frame with `stopwatch`, from now on.
    pub(crate) fn time_with(&mut self, stopwatch: Arc<dyn Clock>) {
        self.stopwatch = Some(Stopwatch(stopwatch));
    }

    /// Takes where the seats of a vehicle are, from the build data: to the right, forward and up
    /// from its origin, in metres.
    pub fn set_seat_offsets(&mut self, offsets: [[f32; 3]; SEAT_COUNT]) {
        self.seat_offsets = offsets;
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
            written: None,
            is_refused: false,
            is_driven_here: false,
            occupancy: Occupancy::EMPTY,
            seat: None,
            put_in: None,
            appeared: MonotonicUs(0),
            losses: 0,
            back_at: MonotonicUs(0),
        });
    }

    /// Ends it: what is in the game, or on its way there, is to go.
    pub fn end(mut self) -> Cleanup {
        for remote in self.entities.drain(..) {
            self.stage.dismiss(remote.body);
        }
        Cleanup(self.stage)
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

    /// The player of this game drives this vehicle from now on. The game moves it.
    pub fn drive(&mut self, vehicle: EntityId) {
        if let Some(remote) = self.find(vehicle) {
            remote.is_driven_here = true;
            remote.leave_to_game();
        }
    }

    /// The player does not drive this vehicle any more: it goes where the server says. `state` is
    /// where that is, when the server has it somewhere else than this game.
    pub fn stop_driving(&mut self, vehicle: EntityId, state: Option<(Tick, EntityState)>) {
        if let Some(remote) = self.find(vehicle)
            && std::mem::replace(&mut remote.is_driven_here, false)
            && let Some((tick, state)) = state
        {
            remote.buffer.push(tick, &state);
        }
    }

    /// Takes the states of a datagram. Entities that come back in an echo are simulated here, and
    /// not shown from what the server says.
    pub fn receive(&mut self, received: &Received<'_>) {
        self.newest = self.newest.max(received.tick);
        for sent in received.records {
            if received.is_echo() {
                self.is_local(sent.entity);
                if let EntityState::Ped(ped) = sent.state {
                    self.viewer = Some(ped.position);
                }
            }
            let Some(remote) = self.find(sent.entity) else {
                continue;
            };
            remote.seen = remote.seen.max(received.tick);
            if received.is_echo() {
                if let EntityState::Vehicle(vehicle) = sent.state {
                    remote.occupancy = vehicle.occupancy;
                }
                remote.leave_to_game();
            } else if !remote.is_driven_here {
                remote.buffer.push(received.tick, &sent.state);
            }
        }
    }

    /// Moves every entity to where it was at `at`, and lets the ones that are not in the game yet
    /// come. To be called once per frame.
    pub fn update(
        &mut self,
        world: &dyn World,
        replica: &Replica,
        at: TickTime,
        now: MonotonicUs,
    ) -> FrameMoves {
        self.drop_unseen();
        let mut moves = self.sample(replica, at);
        let is_coming = |remote: &&Remote| matches!(remote.body, Body::Coming { .. });
        let in_flight = self.entities.iter().filter(is_coming).count();
        self.stage.begin(world, in_flight);
        self.spawn_waiting(world, now);
        for remote in &mut self.entities {
            let Some(Shown { state, .. }) = remote.shown else {
                continue;
            };
            let entity = remote.entity;
            // Those were seen to above.
            if matches!(remote.body, Body::Absent { .. }) {
                continue;
            }
            let step = self
                .stage
                .step(world, &mut remote.body, remote.model, &state, now);
            match step {
                Step::Same => {}
                Step::Appeared { after_us } => {
                    remote.appeared = now;
                    remote.written = None;
                    self.changes.push(Change::Appeared { entity, after_us });
                }
                Step::Failed => self.failed.push_back(entity),
            }
        }
        self.write(world, now, &mut moves);
        self.fill_seats(world, now);
        moves
    }

    /// Shows those that are in the game where they are to be.
    fn write(&mut self, world: &dyn World, now: MonotonicUs, moves: &mut FrameMoves) {
        let started = self.stopwatch.as_ref().map(|clock| clock.0.monotonic_us());
        self.frames = self.frames.wrapping_add(1);
        for remote in &mut self.entities {
            let (Body::There(handle), Some(Shown { state, .. })) = (remote.body, remote.shown)
            else {
                continue;
            };
            let entity = remote.entity;
            let is_turn = self.frames.wrapping_add(entity.index()) % REWRITE_EVERY == 0;
            match show(world, handle, &state, &mut remote.written, is_turn) {
                // It sits in a vehicle.
                Ok(None) => remote.is_refused = false,
                Ok(Some(writes)) => {
                    moves.calls += 1 + writes;
                    moves.moved += usize::from(writes > 0);
                    remote.is_refused = false;
                    remote.put_in = None;
                }
                Err(error) => {
                    moves.calls += 1;
                    moves.refused += 1;
                    if error == Error::UnknownEntity(handle) {
                        self.changes.push(Change::Vanished(entity));
                        remote.lose(now);
                    } else if !std::mem::replace(&mut remote.is_refused, true) {
                        let kind = remote.kind;
                        tracing::warn!(?entity, ?kind, %error, "the game does not move this");
                    }
                }
            }
        }
        if let (Some(clock), Some(started)) = (&self.stopwatch, started) {
            let took = clock.0.monotonic_us().0 - started.0;
            moves.write_us = u32::try_from(took).unwrap_or(0);
        }
    }

    /// Asks for what is not in the game yet while there is room, the nearest first: who stands
    /// next to the player is not the last to be seen.
    fn spawn_waiting(&mut self, world: &dyn World, now: MonotonicUs) {
        if !self.stage.has_room() {
            return;
        }
        self.waiting.clear();
        for (index, remote) in self.entities.iter().enumerate() {
            let is_due = matches!(remote.body, Body::Absent { .. }) && now.0 >= remote.back_at.0;
            if let Some(shown) = remote.shown
                && is_due
            {
                let distance = distance_squared(self.viewer, &shown.state);
                self.waiting.push((distance, index));
            }
        }
        self.waiting
            .sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for &(_, index) in &self.waiting {
            if !self.stage.has_room() {
                break;
            }
            let remote = &mut self.entities[index];
            let Some(Shown { state, .. }) = remote.shown else {
                continue;
            };
            let step = self
                .stage
                .step(world, &mut remote.body, remote.model, &state, now);
            if step == Step::Failed {
                self.failed.push_back(remote.entity);
            }
        }
    }

    /// Puts the peds that sit somewhere into their vehicles. The game carries them from then on.
    fn fill_seats(&mut self, world: &dyn World, now: MonotonicUs) {
        for index in 0..self.entities.len() {
            let remote = &self.entities[index];
            let (Body::There(ped), Some((vehicle, seat))) = (remote.body, remote.seat) else {
                continue;
            };
            let Some(place) = self.handle(vehicle).map(|vehicle| (vehicle, seat)) else {
                continue;
            };
            if remote.put_in == Some(place) {
                continue;
            }
            let put = world.ped(ped);
            let put = put.and_then(|ped| ped.put_in_vehicle(place.0, seat_in_game(seat)));
            match put {
                Ok(()) => self.entities[index].put_in = Some(place),
                // A ped in a seat is not moved, so this is where its loss shows.
                Err(Error::UnknownEntity(gone)) if gone == ped => {
                    let entity = self.entities[index].entity;
                    self.changes.push(Change::Vanished(entity));
                    self.entities[index].lose(now);
                }
                // Who sat there before may still get out in this frame.
                Err(error) => tracing::debug!(?vehicle, ?seat, %error, "not in its seat yet"),
            }
        }
    }

    /// Finds who sits where. The server says so in the vehicle, and nothing about where a seat is:
    /// its occupant is shown where the vehicle is shown.
    fn find_seats(&mut self, replica: &Replica) {
        for remote in &mut self.entities {
            remote.seat = None;
        }
        for index in 0..self.entities.len() {
            let Remote {
                entity: vehicle,
                occupancy,
                shown,
                ..
            } = self.entities[index];
            if occupancy == Occupancy::EMPTY {
                continue;
            }
            for (seat, offset) in SEATS.into_iter().zip(self.seat_offsets) {
                let occupant = occupancy.get(seat).and_then(|ped| replica.resolve(ped));
                let Some(remote) = occupant.and_then(|ped| self.find(ped)) else {
                    continue;
                };
                if !remote.is_attached() {
                    continue;
                }
                remote.seat = Some((vehicle, seat));
                if let Some(EntityState::Vehicle(vehicle)) = shown.map(|shown| shown.state)
                    && let Some(Shown { state, .. }) = &mut remote.shown
                    && let EntityState::Ped(ped) = state
                {
                    let yaw = vehicle.rotation[0];
                    ped.position = seat_position(vehicle.position, yaw, offset);
                    ped.yaw = yaw;
                }
            }
        }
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
    pub fn sample(&mut self, replica: &Replica, at: TickTime) -> FrameMoves {
        let mut moves = FrameMoves::default();
        for remote in &mut self.entities {
            remote.shown = remote.buffer.sample(at);
            let Some(shown) = remote.shown else { continue };
            if let EntityState::Vehicle(vehicle) = shown.state {
                remote.occupancy = vehicle.occupancy;
            }
            moves.shown += 1;
            moves.stalled += usize::from(shown.source.is_stalled());
            if shown.source != Source::Oldest {
                let depth = remote.buffer.depth(at);
                moves.depth = Some(moves.depth.map_or(depth, |least| least.min(depth)));
            }
        }
        self.find_seats(replica);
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

    /// Those that are in the game, and what they are there.
    pub fn there(&self) -> impl Iterator<Item = (EntityId, EntityHandle)> {
        let there = |remote: &'_ Remote| match remote.body {
            Body::There(handle) => Some((remote.entity, handle)),
            _ => None,
        };
        self.entities.iter().filter_map(there)
    }

    /// The entity that is `handle` in the game.
    pub fn named(&self, handle: EntityHandle) -> Option<EntityId> {
        let mut entities = self.entities.iter();
        let remote = entities.find(|it| it.body == Body::There(handle))?;
        Some(remote.entity)
    }

    /// The vehicle an entity was shown in by the last frame, and its seat.
    pub fn seat(&self, entity: EntityId) -> Option<(EntityId, Seat)> {
        self.entities.iter().find(|it| it.entity == entity)?.seat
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

/// Zero while it is not known where the player is.
fn distance_squared(from: Option<[f32; 3]>, state: &EntityState) -> f32 {
    let to = match state {
        EntityState::Ped(ped) => ped.position,
        EntityState::Vehicle(vehicle) => vehicle.position,
    };
    let Some(from) = from else { return 0.0 };
    from.iter().zip(to).map(|(a, b)| (a - b) * (a - b)).sum()
}

/// Looks the entity up, which is where its loss shows, and gives the game what it does not have
/// yet, or all of it in its turn. Gives how much was written. `None` when there was nothing to
/// look up: a ped in a vehicle goes where that goes.
fn show(
    world: &dyn World,
    handle: EntityHandle,
    state: &EntityState,
    written: &mut Option<Pose>,
    is_turn: bool,
) -> Result<Option<usize>> {
    // Stays `None` when a write fails, so that the next frame tries again.
    let known = written.take().filter(|_| !is_turn);
    let (to, writes) = match state {
        EntityState::Ped(ped) if ped.flags.contains(PedFlags::ATTACHED) => return Ok(None),
        EntityState::Ped(ped) => {
            let to = (ped.position, ped.yaw);
            (to, place(world.ped(handle)?, to, known)?)
        }
        EntityState::Vehicle(vehicle) => {
            let to = (vehicle.position, vehicle.rotation[0]);
            (to, place(world.vehicle(handle)?, to, known)?)
        }
    };
    *written = Some(to);
    Ok(Some(writes))
}

/// Writes what differs from `known`, or both without it.
fn place<E: Entity + ?Sized>(entity: &E, to: Pose, known: Option<Pose>) -> Result<usize> {
    let ([x, y, z], yaw) = to;
    let mut writes = 0;
    if known.is_none_or(|(position, _)| position != to.0) {
        entity.set_position(Vec3 { x, y, z })?;
        writes += 1;
    }
    if known.is_none_or(|(_, heading)| heading != yaw) {
        entity.set_heading(Heading(yaw.to_degrees()))?;
        writes += 1;
    }
    Ok(writes)
}
