//! The entities SixM knows, and what can be done with one (game-adapter.md §11 and §14).
//!
//! A native that gets an entity that is gone may crash the game, and the game removes entities when it
//! likes. So each is looked for once in every tick in which it is used.

use std::sync::Arc;

use sixm_game_api::{
    AnimationState, Entity, EntityHandle, EntityKind, Error, Heading, MovementState, Ped, Result,
    Seat, Vec3, Vehicle,
};

use crate::invoker::Invoker;
use crate::player::{seat_number, velocity};
use crate::raw::Process;
use crate::world::Shared;

/// Entities there is a place for, with the ped of the local player: as many as the fake has.
pub(crate) const PLACES: usize = 1_024;
/// The place of the local ped.
const LOCAL: usize = 0;

/// One entity SixM knows.
#[derive(Clone, Copy, Debug)]
struct Known {
    entity: EntityHandle,
    kind: EntityKind,
    /// The last tick in which it was seen in the world.
    seen: u64,
}

/// Every entity SixM knows, each in a place that it keeps.
pub(crate) struct Entities {
    places: Box<[Option<Known>]>,
    tick: u64,
}

impl Entities {
    pub fn new() -> Self {
        Self {
            places: vec![None; PLACES].into(),
            tick: 0,
        }
    }

    pub fn next_tick(&mut self) {
        self.tick += 1;
    }

    /// How many there are.
    pub fn len(&self) -> usize {
        self.places.iter().flatten().count()
    }

    /// Takes in an entity that was just seen in the world.
    pub fn add(&mut self, kind: EntityKind, entity: EntityHandle) {
        // The game may use the handle of an entity that is gone.
        let same = self.place_of(entity);
        let is_free = |&index: &usize| self.places[index].is_none();
        let place = same.or_else(|| (LOCAL + 1..PLACES).find(is_free));
        let Some(place) = place else {
            tracing::error!(?kind, "no place for an entity, which stays in the world");
            return;
        };
        self.put(place, kind, entity);
    }

    fn put(&mut self, place: usize, kind: EntityKind, entity: EntityHandle) {
        self.places[place] = Some(Known {
            entity,
            kind,
            seen: self.tick,
        });
    }

    fn place_of(&self, entity: EntityHandle) -> Option<usize> {
        let is_it = |known: &Option<Known>| known.is_some_and(|known| known.entity == entity);
        self.places.iter().position(is_it)
    }

    /// The place and the kind of an entity that is in the world. The local ped is one SixM did not
    /// create, so it is asked for.
    pub fn find<P: Process>(
        &mut self,
        invoker: &mut Invoker<P>,
        entity: EntityHandle,
    ) -> Result<(usize, EntityKind)> {
        let unknown = Error::UnknownEntity(entity);
        let Some(place) = self.place_of(entity) else {
            if entity == EntityHandle::default() || invoker.player_ped()? != Some(entity) {
                return Err(unknown);
            }
            self.put(LOCAL, EntityKind::Ped, entity);
            return Ok((LOCAL, EntityKind::Ped));
        };
        self.alive(invoker, place).map(|known| (place, known.kind))
    }

    fn alive<P: Process>(&mut self, invoker: &mut Invoker<P>, place: usize) -> Result<Known> {
        let known = self.places[place].as_mut();
        let known = known.ok_or(Error::UnknownEntity(EntityHandle::default()))?;
        if known.seen != self.tick {
            if !invoker.exists(known.entity)? {
                let gone = known.entity;
                self.places[place] = None;
                return Err(Error::UnknownEntity(gone));
            }
            known.seen = self.tick;
        }
        Ok(*known)
    }

    /// Forgets an entity.
    pub fn remove(&mut self, place: usize) {
        self.places[place] = None;
    }
}

/// One place. It shows whatever entity is there.
pub(crate) struct View<P> {
    pub place: usize,
    pub game: Arc<Shared<P>>,
}

impl<P: Process> View<P> {
    /// Asks the game about the entity, if it is still there.
    fn ask<T>(
        &self,
        ask: impl FnOnce(&mut Invoker<P>, EntityHandle) -> crate::Result<T>,
    ) -> Result<T> {
        let state = &mut *self.game.state();
        let known = state.entities.alive(&mut state.invoker, self.place)?;
        Ok(ask(&mut state.invoker, known.entity)?)
    }
}

fn finite(numbers: &[f32], or: &'static str) -> Result<()> {
    if numbers.iter().all(|number| number.is_finite()) {
        Ok(())
    } else {
        Err(Error::InvalidArgument(or))
    }
}

/// Refuses a position that is none.
pub(crate) fn check_position(Vec3 { x, y, z }: Vec3) -> Result<()> {
    finite(&[x, y, z], "a position that is not finite")
}

/// Refuses a heading that is none.
pub(crate) fn check_heading(heading: Heading) -> Result<()> {
    finite(&[heading.0], "a heading that is not finite")
}

impl<P: Process> Entity for View<P> {
    fn handle(&self) -> EntityHandle {
        let known = self.game.state().entities.places[self.place];
        known.map_or(EntityHandle::default(), |known| known.entity)
    }

    fn exists(&self) -> bool {
        self.ask(|_, _| Ok(())).is_ok()
    }

    fn position(&self) -> Result<Vec3> {
        self.ask(Invoker::coords)
    }

    fn heading(&self) -> Result<Heading> {
        self.ask(Invoker::heading)
    }

    /// Takes a ped out of the vehicle it is in. Whoever wants it to stay moves the vehicle.
    fn set_position(&self, position: Vec3) -> Result<()> {
        check_position(position)?;
        self.ask(|invoker, entity| invoker.set_coords(entity, position))
    }

    fn set_heading(&self, heading: Heading) -> Result<()> {
        check_heading(heading)?;
        self.ask(|invoker, entity| invoker.set_heading(entity, heading))
    }

    fn set_frozen(&self, frozen: bool) -> Result<()> {
        self.ask(|invoker, entity| invoker.set_frozen(entity, frozen))
    }

    fn is_collision_loaded(&self) -> Result<bool> {
        self.ask(Invoker::is_collision_loaded)
    }

    fn speed(&self) -> Result<f32> {
        self.ask(Invoker::speed)
    }

    fn velocity(&self) -> Result<Vec3> {
        self.ask(|invoker, entity| Ok(velocity(invoker.speed(entity)?, invoker.forward(entity)?)))
    }

    fn health(&self) -> Result<f32> {
        self.ask(Invoker::health)
    }

    fn set_health(&self, health: f32) -> Result<()> {
        finite(&[health], "a health that is not finite")?;
        self.ask(|invoker, entity| invoker.set_health(entity, health))
    }

    fn is_dead(&self) -> Result<bool> {
        self.ask(Invoker::is_dead)
    }
}

impl<P: Process> Ped for View<P> {
    fn is_in_vehicle(&self) -> Result<bool> {
        self.ask(Invoker::is_in_vehicle)
    }

    fn vehicle(&self) -> Result<Option<EntityHandle>> {
        let seat = self.ask(Invoker::seat_of)?;
        Ok(seat.map(|(vehicle, _)| vehicle))
    }

    fn seat(&self) -> Result<Option<Seat>> {
        Ok(self.ask(Invoker::seat_of)?.map(|(_, seat)| seat))
    }

    fn movement(&self) -> Result<MovementState> {
        self.ask(Invoker::move_blend_ratio).map(MovementState)
    }

    /// Always empty: which clips to ask for is open (question 4 of the design).
    fn animation(&self) -> Result<AnimationState> {
        self.ask(|_, _| Ok(AnimationState::default()))
    }

    fn put_in_vehicle(&self, vehicle: EntityHandle, seat: Seat) -> Result<()> {
        {
            let state = &mut *self.game.state();
            let (_, kind) = state.entities.find(&mut state.invoker, vehicle)?;
            if kind != EntityKind::Vehicle {
                return Err(Error::InvalidArgument("not a vehicle"));
            }
        }
        let number = seat_number(seat);
        let is_free = self.ask(|invoker, ped| {
            let is_free = match invoker.ped_in_seat(vehicle, number)? {
                None => true,
                Some(other) => other == ped,
            };
            if is_free {
                invoker.set_into_vehicle(ped, vehicle, number)?;
            }
            Ok(is_free)
        })?;
        if is_free {
            Ok(())
        } else {
            Err(Error::InvalidArgument("an occupied seat"))
        }
    }
}

impl<P: Process> Vehicle for View<P> {
    fn driver(&self) -> Result<Option<EntityHandle>> {
        self.occupant(Seat::Driver)
    }

    fn occupant(&self, seat: Seat) -> Result<Option<EntityHandle>> {
        self.ask(|invoker, vehicle| invoker.ped_in_seat(vehicle, seat_number(seat)))
    }

    fn seat_count(&self) -> Result<u8> {
        self.ask(Invoker::seat_count)
    }
}
