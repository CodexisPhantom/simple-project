//! A game that is not there, for bots and tests.
//!
//! [`FakeGame`] implements every trait of this crate without a game: a small pool of entities, a
//! local player that [`Controls`] move, and time that comes from the [`Clock`] it is given. The
//! same controls at the same times always give the same positions.
//!
//! It is as strict as a game where that finds bugs: a handle of a deleted entity is refused, the
//! pool can be full, a spawn takes until the next frame. It has no physics: the vehicle the local
//! player drives goes where the player looks, and any other moves only when it is told where it is.

mod entity;

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use sixm_telemetry::Clock;

use crate::{
    Camera, EntityHandle, EntityKind, Error, Frame, Game, Heading, Input, InputEvent, Key,
    ModelKey, MovementState, Ped, PedRequest, Player, PlayerState, Result, Seat, SpawnId,
    SpawnStatus, Tick, Vec3, Vehicle, VehicleRequest, World,
};
use entity::{Body, FakeEntity, Place, lock};

/// Entities the fake world has room for, with the ped of the local player.
pub const POOL: usize = 1_024;
/// Speed of the local ped at full sprint, in m/s.
pub const SPRINT_SPEED: f32 = 7.0;
/// How a ped falls, in m/s² and m/s.
const GRAVITY: f32 = 9.81;
const FASTEST_FALL: f32 = 50.0;
/// Speed of the vehicle the local player drives, with the stick all the way, in m/s.
pub const DRIVE_SPEED: f32 = 15.0;
/// Input events kept for a reader. Beyond that the oldest are lost.
pub const PENDING_EVENTS: usize = 256;

/// The local ped is in the first place of the pool.
const LOCAL: usize = 0;
/// What everything starts with.
const HEALTH: f32 = 100.0;
/// Height of the view above the feet, in metres.
const EYES: f32 = 1.7;
/// A frame at 60 Hz. The fake spends nothing of it.
const FRAME_BUDGET: Duration = Duration::from_micros(16_667);

/// What the player holds down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Controls {
    /// To the right and forward, each from -1 to 1. The length is the part of the sprint speed.
    pub move_axis: [f32; 2],
    /// Where the player looks, and so what forward is.
    pub heading: Heading,
}

/// The time of day and the weather last applied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sky {
    /// Minutes since midnight.
    pub minute_of_day: Option<u16>,
    /// The weather index.
    pub weather: Option<u16>,
}

/// What was done to the single-player world.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Suppression {
    /// Frames in which it was held off, since it was given back last.
    pub held: u64,
    /// The entities there were when it was held off first.
    pub entities_before: usize,
    /// How often it was given back.
    pub restored: u64,
}

/// The whole fake. Calls go through `&self`, as with a real game.
pub struct FakeGame {
    clock: Arc<dyn Clock>,
    state: Arc<Mutex<State>>,
    /// One view of each place, for the traits to borrow.
    entities: Box<[FakeEntity]>,
}

struct State {
    frame: u64,
    /// When the last frame was.
    advanced_us: i64,
    controls: Controls,
    velocity: Vec3,
    captured: bool,
    events: Vec<InputEvent>,
    held: Vec<Key>,
    sky: Sky,
    suppression: Suppression,
    /// Whether no ground reads as loaded.
    is_ground_missing: bool,
    /// How fast the local ped falls, in m/s, while there is nothing below it.
    fall_speed: Option<f32>,
    /// Where the ground was last asked for.
    ground_asked: Option<Vec3>,
    /// What this game cannot suppress.
    missing: Option<&'static str>,
    places: Vec<Place>,
}

impl FakeGame {
    /// A world with only the ped of the local player in it, at `position`.
    pub fn new(clock: Arc<dyn Clock>, model: ModelKey, position: Vec3) -> Self {
        let mut places = vec![Place::default(); POOL];
        places[LOCAL].body = Some(Body {
            kind: EntityKind::Ped,
            model,
            position,
            heading: Heading::default(),
            speed: 0.0,
            velocity: Vec3::default(),
            health: HEALTH,
            movement: MovementState::default(),
            seat: None,
            is_frozen: false,
        });
        let state = Arc::new(Mutex::new(State {
            frame: 0,
            advanced_us: clock.monotonic_us().0,
            controls: Controls::default(),
            velocity: Vec3::default(),
            captured: false,
            events: Vec::with_capacity(PENDING_EVENTS),
            held: Vec::new(),
            sky: Sky::default(),
            suppression: Suppression::default(),
            is_ground_missing: false,
            fall_speed: None,
            ground_asked: None,
            missing: None,
            places,
        }));
        let view = |index| FakeEntity {
            index,
            state: Arc::clone(&state),
        };
        Self {
            entities: (0..POOL).map(view).collect(),
            clock,
            state,
        }
    }

    /// Holds `controls` until the next call. The player ignores them while input is captured.
    pub fn steer(&self, controls: Controls) {
        FakeGame::state(self).controls = controls;
    }

    /// Adds an event for the next [`Input::drain`]. A key counts as held from its press to its
    /// release.
    pub fn push_event(&self, event: InputEvent) {
        let mut state = FakeGame::state(self);
        match event {
            InputEvent::KeyDown(key) if !state.held.contains(&key) => state.held.push(key),
            InputEvent::KeyUp(key) => state.held.retain(|&held| held != key),
            _ => {}
        }
        let events = &mut state.events;
        if events.len() == PENDING_EVENTS {
            events.remove(0);
        }
        events.push(event);
    }

    /// Runs one frame: completes spawns, and moves the local ped for the time since the last one.
    pub fn advance(&self) {
        let now = self.clock.monotonic_us().0;
        let mut state = FakeGame::state(self);
        let elapsed = now.saturating_sub(state.advanced_us).max(0) as f32 / 1e6;
        state.advanced_us = now;
        state.frame += 1;
        let (mut controls, captured) = (state.controls, state.captured);
        if captured {
            controls.move_axis = [0.0; 2];
        }
        // Deleted, like any other ped can be.
        let Some(body) = &mut state.places[LOCAL].body else {
            return;
        };
        if body.is_frozen {
            state.velocity = Vec3::default();
            return;
        }
        if let Some((vehicle, Seat::Driver)) = body.seat {
            let (blend, velocity) = walk(&controls, DRIVE_SPEED);
            state.drive(
                vehicle,
                controls.heading,
                blend * DRIVE_SPEED,
                velocity,
                elapsed,
            );
            state.velocity = velocity;
            return;
        }
        let (blend, velocity) = if body.seat.is_some() {
            (0.0, Vec3::default())
        } else {
            walk(&controls, SPRINT_SPEED)
        };
        if body.seat.is_none() && !captured {
            body.heading = controls.heading;
        }
        body.movement = MovementState(blend);
        body.speed = blend * SPRINT_SPEED;
        body.velocity = velocity;
        body.position.x += velocity.x * elapsed;
        body.position.y += velocity.y * elapsed;
        state.velocity = velocity;
        if let Some(speed) = state.fall_speed {
            let speed = (speed + GRAVITY * elapsed).min(FASTEST_FALL);
            state.fall_speed = Some(speed);
            state.velocity.z = -speed;
            if let Some(body) = &mut state.places[LOCAL].body {
                body.position.z -= speed * elapsed;
            }
        }
    }

    /// Takes the ground from under the local ped, or puts it back. A move does not slow a fall.
    pub fn fall(&self, is_falling: bool) {
        FakeGame::state(self).fall_speed = is_falling.then_some(0.0);
    }

    /// The environment as [`World::set_time_of_day`] and [`World::set_weather`] left it.
    pub fn sky(&self) -> Sky {
        FakeGame::state(self).sky
    }

    /// What [`World::suppress_single_player_state`] and [`World::restore_single_player_state`] did.
    pub fn suppression(&self) -> Suppression {
        FakeGame::state(self).suppression
    }

    /// Whether the ground reads as loaded around any entity, which it does from the start.
    pub fn load_ground(&self, is_loaded: bool) {
        FakeGame::state(self).is_ground_missing = !is_loaded;
    }

    /// Where [`World::request_collision`] last asked for the ground.
    pub fn ground_asked(&self) -> Option<Vec3> {
        FakeGame::state(self).ground_asked
    }

    /// Whether the ped of the local player is held where it is.
    pub fn is_frozen(&self) -> bool {
        let state = FakeGame::state(self);
        state.body(LOCAL).is_some_and(|body| body.is_frozen)
    }

    /// From now on the game cannot suppress `native`, as a build that lacks it.
    pub fn cannot_suppress(&self, native: &'static str) {
        FakeGame::state(self).missing = Some(native);
    }

    /// How many entities there are, with the ped of the local player.
    pub fn entity_count(&self) -> usize {
        let state = FakeGame::state(self);
        let exists = |&index: &usize| state.body(index).is_some();
        (0..POOL).filter(exists).count()
    }

    /// The model of an entity.
    pub fn model(&self, handle: EntityHandle) -> Result<ModelKey> {
        let state = FakeGame::state(self);
        let body = state.body(state.find(handle)?);
        body.map(|body| body.model)
            .ok_or(Error::UnknownEntity(handle))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    fn find(&self, handle: EntityHandle, kind: EntityKind) -> Result<&FakeEntity> {
        let state = FakeGame::state(self);
        let index = state.find(handle)?;
        if state.body(index).is_some_and(|body| body.kind != kind) {
            return Err(Error::InvalidArgument("an entity of the other kind"));
        }
        Ok(&self.entities[index])
    }

    fn spawn(
        &self,
        kind: EntityKind,
        model: ModelKey,
        position: Vec3,
        heading: Heading,
    ) -> Result<SpawnId> {
        let numbers = [position.x, position.y, position.z, heading.0];
        if !numbers.iter().all(|number| number.is_finite()) {
            return Err(Error::InvalidArgument("a position that is not finite"));
        }
        let mut state = FakeGame::state(self);
        let from_frame = state.frame + 1;
        // The local ped keeps its place, even when it is deleted.
        let free = (LOCAL + 1..POOL).find(|&index| state.places[index].body.is_none());
        let index = free.ok_or(Error::NotReady("room in the entity pool"))?;
        let place = &mut state.places[index];
        place.from_frame = from_frame;
        place.body = Some(Body {
            kind,
            model,
            position,
            heading,
            speed: 0.0,
            velocity: Vec3::default(),
            health: HEALTH,
            movement: MovementState::default(),
            seat: None,
            is_frozen: false,
        });
        Ok(spawn_id(index, place.generation))
    }
}

/// The place in the low bits, and as much of the generation as there is room for.
fn spawn_id(index: usize, generation: u32) -> SpawnId {
    SpawnId(generation.wrapping_mul(POOL as u32) | index as u32)
}

/// The part of the `top` speed that `controls` ask for, and the velocity.
fn walk(controls: &Controls, top: f32) -> (f32, Vec3) {
    let [right, forward] = controls.move_axis;
    let length = right.hypot(forward);
    if !length.is_finite() || length == 0.0 {
        return (0.0, Vec3::default());
    }
    let blend = length.min(1.0);
    // Heading 0 looks along +y, and turns to the left.
    let (sin, cos) = controls.heading.0.to_radians().sin_cos();
    let speed = blend * top / length;
    let velocity = Vec3 {
        x: (right * cos - forward * sin) * speed,
        y: (right * sin + forward * cos) * speed,
        z: 0.0,
    };
    (blend, velocity)
}

impl Game for FakeGame {
    fn world(&self) -> &dyn World {
        self
    }

    fn player(&self) -> Result<&dyn Player> {
        Ok(self)
    }

    fn input(&self) -> &dyn Input {
        self
    }

    fn camera(&self) -> &dyn Camera {
        self
    }

    fn tick(&self) -> &dyn Tick {
        self
    }

    fn frame(&self) -> &dyn Frame {
        self
    }
}

impl World for FakeGame {
    fn entity(&self, handle: EntityHandle) -> Option<EntityKind> {
        let state = FakeGame::state(self);
        let body = state.body(state.find(handle).ok()?)?;
        Some(body.kind)
    }

    fn ped(&self, handle: EntityHandle) -> Result<&dyn Ped> {
        Ok(self.find(handle, EntityKind::Ped)?)
    }

    fn vehicle(&self, handle: EntityHandle) -> Result<&dyn Vehicle> {
        Ok(self.find(handle, EntityKind::Vehicle)?)
    }

    /// Every model is there.
    fn request_model(&self, _model: ModelKey) -> Result<()> {
        Ok(())
    }

    fn spawn_ped(&self, request: PedRequest) -> Result<SpawnId> {
        let PedRequest {
            model,
            position,
            heading,
        } = request;
        self.spawn(EntityKind::Ped, model, position, heading)
    }

    fn spawn_vehicle(&self, request: VehicleRequest) -> Result<SpawnId> {
        let VehicleRequest {
            model,
            position,
            heading,
        } = request;
        self.spawn(EntityKind::Vehicle, model, position, heading)
    }

    fn spawn_status(&self, id: SpawnId) -> SpawnStatus {
        let state = FakeGame::state(self);
        let index = id.0 as usize % POOL;
        let place = &state.places[index];
        if place.body.is_none() || spawn_id(index, place.generation) != id {
            SpawnStatus::Failed
        } else if place.from_frame > state.frame {
            SpawnStatus::Pending
        } else {
            SpawnStatus::Done(state.handle(index))
        }
    }

    fn delete(&self, handle: EntityHandle) -> Result<()> {
        FakeGame::state(self).delete(handle)
    }

    fn request_collision(&self, at: Vec3) -> Result<()> {
        FakeGame::state(self).ground_asked = Some(at);
        Ok(())
    }

    /// There is no single-player state: it is only written down.
    fn suppress_single_player_state(&self) -> Result<()> {
        let entities = self.entity_count();
        let mut state = FakeGame::state(self);
        if state.suppression.held == 0 {
            state.suppression.entities_before = entities;
        }
        state.suppression.held += 1;
        let missing = state.missing;
        missing.map_or(Ok(()), |native| Err(Error::NotInBuild { native }))
    }

    fn set_time_of_day(&self, minute_of_day: u16) -> Result<()> {
        if minute_of_day >= 24 * 60 {
            return Err(Error::InvalidArgument("a minute after the end of the day"));
        }
        FakeGame::state(self).sky.minute_of_day = Some(minute_of_day);
        Ok(())
    }

    fn set_weather(&self, weather_index: u16) -> Result<()> {
        FakeGame::state(self).sky.weather = Some(weather_index);
        Ok(())
    }

    fn restore_single_player_state(&self) {
        let mut state = FakeGame::state(self);
        state.sky = Sky::default();
        state.suppression = Suppression {
            restored: state.suppression.restored + 1,
            ..Suppression::default()
        };
    }
}

impl Player for FakeGame {
    fn ped(&self) -> Result<EntityHandle> {
        let state = FakeGame::state(self);
        let exists = state.body(LOCAL).map(|_| state.handle(LOCAL));
        exists.ok_or(Error::NotReady("the local ped"))
    }

    fn state(&self) -> Result<PlayerState> {
        let state = FakeGame::state(self);
        let body = state.body(LOCAL).ok_or(Error::NotReady("the local ped"))?;
        Ok(PlayerState {
            position: body.position,
            heading: body.heading,
            velocity: state.velocity,
            movement: body.movement,
            vehicle: body.seat.map_or(EntityHandle::default(), |(it, _)| it),
            seat: body.seat.map(|(_, seat)| seat),
            ..PlayerState::default()
        })
    }

    fn in_vehicle(&self) -> Result<Option<(EntityHandle, Seat)>> {
        let state = FakeGame::state(self);
        let body = state.body(LOCAL).ok_or(Error::NotReady("the local ped"))?;
        Ok(body.seat)
    }
}

impl Camera for FakeGame {
    fn position(&self) -> Result<Vec3> {
        let mut eyes = Player::state(self)?.position;
        eyes.z += EYES;
        Ok(eyes)
    }

    fn forward(&self) -> Result<Vec3> {
        let (sin, cos) = FakeGame::state(self)
            .controls
            .heading
            .0
            .to_radians()
            .sin_cos();
        Ok(Vec3 {
            x: -sin,
            y: cos,
            z: 0.0,
        })
    }
}

impl Input for FakeGame {
    fn capture(&self) -> Result<()> {
        FakeGame::state(self).captured = true;
        Ok(())
    }

    fn release(&self) -> Result<()> {
        FakeGame::state(self).captured = false;
        Ok(())
    }

    fn captured(&self) -> bool {
        FakeGame::state(self).captured
    }

    fn is_down(&self, key: Key) -> bool {
        FakeGame::state(self).held.contains(&key)
    }

    fn drain(&self, out: &mut Vec<InputEvent>) -> usize {
        let events = &mut FakeGame::state(self).events;
        let count = events.len().min(out.capacity() - out.len());
        out.extend(events.drain(..count));
        count
    }
}

impl Tick for FakeGame {
    fn frame(&self) -> u64 {
        FakeGame::state(self).frame
    }

    fn thread(&self) -> i64 {
        1
    }

    fn elected(&self) -> bool {
        true
    }
}

impl Frame for FakeGame {
    fn presented(&self) -> u64 {
        FakeGame::state(self).frame
    }

    fn budget_left(&self) -> Duration {
        FRAME_BUDGET
    }
}

#[cfg(test)]
mod tests;
