//! The entities of the fake world.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::State;
use crate::{
    AnimationState, Entity, EntityHandle, EntityKind, Error, Heading, ModelKey, MovementState, Ped,
    Result, Seat, Vec3, Vehicle,
};

/// Seats of every fake vehicle.
const SEATS: u8 = 4;

/// Where an entity can be. A place is used again after its entity is gone, under another
/// generation, so that an old handle names nothing.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Place {
    /// How many entities were here before.
    pub generation: u32,
    /// The frame from which on the entity exists.
    pub from_frame: u64,
    pub body: Option<Body>,
}

/// What there is to know of one entity.
#[derive(Clone, Copy, Debug)]
pub(super) struct Body {
    pub kind: EntityKind,
    pub model: ModelKey,
    pub position: Vec3,
    pub heading: Heading,
    pub speed: f32,
    pub velocity: Vec3,
    pub health: f32,
    pub movement: MovementState,
    /// The vehicle a ped sits in.
    pub seat: Option<(EntityHandle, Seat)>,
    /// Held where it is: it does not walk.
    pub is_frozen: bool,
}

/// One place of the pool. It shows whatever entity is there, as a pointer into a game would.
pub(super) struct FakeEntity {
    pub index: usize,
    pub state: Arc<Mutex<State>>,
}

pub(super) fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl State {
    /// The handle of the place, whether something is there or not. Zero in `a` means none.
    pub fn handle(&self, index: usize) -> EntityHandle {
        EntityHandle {
            a: index as u64 + 1,
            b: u64::from(self.places[index].generation),
        }
    }

    /// The place `handle` names, if its entity still exists.
    pub fn find(&self, handle: EntityHandle) -> Result<usize> {
        let index = usize::try_from(handle.a)
            .ok()
            .and_then(|a| a.checked_sub(1));
        index
            .filter(|&index| self.body(index).is_some() && self.handle(index) == handle)
            .ok_or(Error::UnknownEntity(handle))
    }

    /// The entity at a place, once it exists.
    pub fn body(&self, index: usize) -> Option<&Body> {
        let place = self.places.get(index)?;
        let exists = place.from_frame <= self.frame;
        place.body.as_ref().filter(|_| exists)
    }

    fn body_mut(&mut self, index: usize) -> Option<&mut Body> {
        let place = self.places.get_mut(index)?;
        let exists = place.from_frame <= self.frame;
        place.body.as_mut().filter(|_| exists)
    }

    /// The ped in a seat.
    fn occupant(&self, vehicle: EntityHandle, seat: Seat) -> Option<EntityHandle> {
        let sits = |&index: &usize| {
            let body = self.body(index);
            body.is_some_and(|body| body.seat == Some((vehicle, seat)))
        };
        (0..self.places.len())
            .find(sits)
            .map(|index| self.handle(index))
    }

    /// Changes everyone in `vehicle`.
    fn for_occupants(&mut self, vehicle: EntityHandle, mut change: impl FnMut(&mut Body)) {
        let bodies = self.places.iter_mut().filter_map(|it| it.body.as_mut());
        bodies
            .filter(|body| body.seat.is_some_and(|(inside, _)| inside == vehicle))
            .for_each(&mut change);
    }

    /// Moves a vehicle and everyone in it for `elapsed` seconds. One that stands does not turn.
    pub fn drive(
        &mut self,
        vehicle: EntityHandle,
        heading: Heading,
        speed: f32,
        velocity: Vec3,
        elapsed: f32,
    ) {
        let Some(body) = self.find(vehicle).ok().and_then(|it| self.body_mut(it)) else {
            return;
        };
        (body.speed, body.velocity) = (speed, velocity);
        if speed == 0.0 {
            return;
        }
        body.heading = heading;
        body.position.x += velocity.x * elapsed;
        body.position.y += velocity.y * elapsed;
        let position = body.position;
        self.for_occupants(vehicle, |occupant| {
            (occupant.position, occupant.heading) = (position, heading);
        });
    }

    /// Takes an entity out of the world. Whoever sat in it stands where it was.
    pub fn delete(&mut self, handle: EntityHandle) -> Result<()> {
        let index = self.find(handle)?;
        self.for_occupants(handle, |body| body.seat = None);
        let place = &mut self.places[index];
        place.body = None;
        place.generation = place.generation.wrapping_add(1);
        Ok(())
    }
}

impl FakeEntity {
    fn read<T>(&self, read: impl FnOnce(&State, &Body) -> T) -> Result<T> {
        let state = lock(&self.state);
        match state.body(self.index) {
            Some(body) => Ok(read(&state, body)),
            None => Err(Error::UnknownEntity(state.handle(self.index))),
        }
    }
}

impl Entity for FakeEntity {
    fn handle(&self) -> EntityHandle {
        lock(&self.state).handle(self.index)
    }

    fn exists(&self) -> bool {
        self.read(|_, _| ()).is_ok()
    }

    fn position(&self) -> Result<Vec3> {
        self.read(|_, body| body.position)
    }

    fn heading(&self) -> Result<Heading> {
        self.read(|_, body| body.heading)
    }

    /// Takes the occupants of a vehicle along, and a ped out of the vehicle it is in.
    fn set_position(&self, position: Vec3) -> Result<()> {
        if ![position.x, position.y, position.z]
            .iter()
            .all(|it| it.is_finite())
        {
            return Err(Error::InvalidArgument("a position that is not finite"));
        }
        let mut state = lock(&self.state);
        let handle = state.handle(self.index);
        let body = state.body_mut(self.index);
        let body = body.ok_or(Error::UnknownEntity(handle))?;
        body.position = position;
        body.seat = None;
        state.for_occupants(handle, |occupant| occupant.position = position);
        Ok(())
    }

    fn set_heading(&self, heading: Heading) -> Result<()> {
        if !heading.0.is_finite() {
            return Err(Error::InvalidArgument("a heading that is not finite"));
        }
        let mut state = lock(&self.state);
        let handle = state.handle(self.index);
        let body = state.body_mut(self.index);
        body.ok_or(Error::UnknownEntity(handle))?.heading = heading;
        Ok(())
    }

    fn set_frozen(&self, frozen: bool) -> Result<()> {
        let mut state = lock(&self.state);
        let handle = state.handle(self.index);
        let body = state.body_mut(self.index);
        body.ok_or(Error::UnknownEntity(handle))?.is_frozen = frozen;
        Ok(())
    }

    fn is_collision_loaded(&self) -> Result<bool> {
        self.read(|state, _| !state.is_ground_missing)
    }

    fn speed(&self) -> Result<f32> {
        self.read(|_, body| body.speed)
    }

    fn velocity(&self) -> Result<Vec3> {
        self.read(|state, body| {
            let vehicle = body.seat.and_then(|(vehicle, _)| state.find(vehicle).ok());
            let vehicle = vehicle.and_then(|index| state.body(index));
            vehicle.unwrap_or(body).velocity
        })
    }

    fn health(&self) -> Result<f32> {
        self.read(|_, body| body.health)
    }

    fn set_health(&self, health: f32) -> Result<()> {
        if !health.is_finite() {
            return Err(Error::InvalidArgument("a health that is not finite"));
        }
        let mut state = lock(&self.state);
        let handle = state.handle(self.index);
        let body = state.body_mut(self.index);
        body.ok_or(Error::UnknownEntity(handle))?.health = health;
        Ok(())
    }

    /// Nothing dies here, whatever its health.
    fn is_dead(&self) -> Result<bool> {
        self.read(|_, _| false)
    }
}

impl Ped for FakeEntity {
    fn is_in_vehicle(&self) -> Result<bool> {
        self.read(|_, body| body.seat.is_some())
    }

    fn vehicle(&self) -> Result<Option<EntityHandle>> {
        self.read(|_, body| body.seat.map(|(vehicle, _)| vehicle))
    }

    fn seat(&self) -> Result<Option<Seat>> {
        self.read(|_, body| body.seat.map(|(_, seat)| seat))
    }

    fn movement(&self) -> Result<MovementState> {
        self.read(|_, body| body.movement)
    }

    /// There are no animations.
    fn animation(&self) -> Result<AnimationState> {
        self.read(|_, _| AnimationState::default())
    }

    fn put_in_vehicle(&self, vehicle: EntityHandle, seat: Seat) -> Result<()> {
        let mut state = lock(&self.state);
        let handle = state.handle(self.index);
        let position = match state.body(state.find(vehicle)?) {
            Some(body) if body.kind == EntityKind::Vehicle => body.position,
            _ => return Err(Error::InvalidArgument("not a vehicle")),
        };
        if state.occupant(vehicle, seat).is_some_and(|it| it != handle) {
            return Err(Error::InvalidArgument("an occupied seat"));
        }
        let body = state.body_mut(self.index);
        let body = body.ok_or(Error::UnknownEntity(handle))?;
        body.seat = Some((vehicle, seat));
        body.position = position;
        Ok(())
    }
}

impl Vehicle for FakeEntity {
    fn driver(&self) -> Result<Option<EntityHandle>> {
        self.occupant(Seat::Driver)
    }

    fn occupant(&self, seat: Seat) -> Result<Option<EntityHandle>> {
        self.read(|state, _| state.occupant(state.handle(self.index), seat))
    }

    fn seat_count(&self) -> Result<u8> {
        self.read(|_, _| SEATS)
    }
}
