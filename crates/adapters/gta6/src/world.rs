//! The game as the core crates see it (game-adapter.md §11).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use sixm_game_api::{
    Camera, EntityHandle, EntityKind, Error, Frame, Game, Input, ModelKey, Ped, PedRequest, Player,
    PlayerState, Result, Seat, SpawnId, SpawnStatus, Tick, Vec3, Vehicle, VehicleRequest, World,
};

use crate::build_data::Slot;
use crate::camera;
use crate::cell::{Cell, int};
use crate::entity::{Entities, PLACES, View, check_heading, check_position};
use crate::invoker::{Invoker, SlotValues};
use crate::raw::Process;
use crate::spawn::{SpawnRequest, Spawner};

/// Ticks in which a deleted entity has to be gone (initial).
const FAREWELL: u64 = 60;

/// The running game. It answers during a tick, on the script thread, and refuses at any other time.
pub struct Gta6Game<P> {
    shared: Arc<Shared<P>>,
    /// One view of each place, for the traits to borrow.
    views: Box<[View<P>]>,
    host: Host,
}

/// What a game has that no native tells: it comes from the hooks of the host.
pub struct Host {
    /// The keyboard and the mouse.
    pub input: Arc<dyn Input>,
    /// Where the tick is.
    pub tick: Arc<dyn Tick>,
    /// What was presented.
    pub frame: Arc<dyn Frame>,
}

/// What the game and the views of its entities work with.
pub(crate) struct Shared<P> {
    /// Only the script thread takes it for longer than a refusal, so nobody waits.
    state: Mutex<State<P>>,
}

pub(crate) struct State<P> {
    pub invoker: Invoker<P>,
    pub entities: Entities,
    spawner: Spawner,
    leaving: VecDeque<Leaving>,
    /// How many of them were not looked at in this tick yet.
    left: usize,
    tick: u64,
    hold: Hold,
}

/// What the game is held to. Its scripts give the game their own back now and then, and some of it
/// lasts one frame anyway, so the calls are made again for as long as the client keeps asking.
#[derive(Default)]
struct Hold {
    /// The world was asked to be empty, and this was not done yet.
    is_due: bool,
    /// Frames in which it was held.
    frames: u64,
    /// The weather the game was given last.
    weather: Option<Cell>,
}

/// An entity that is to go.
struct Leaving {
    entity: EntityHandle,
    /// The tick in which the game was told.
    told: Option<u64>,
}

impl<P> Shared<P> {
    pub fn state(&self) -> MutexGuard<'_, State<P>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<P: Process> Gta6Game<P> {
    /// The game that `invoker` calls and in which `spawner` creates.
    pub fn new(invoker: Invoker<P>, spawner: Spawner, host: Host) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                invoker,
                entities: Entities::new(),
                spawner,
                leaving: VecDeque::new(),
                left: 0,
                tick: 0,
                hold: Hold::default(),
            }),
        });
        let view = |place| View {
            place,
            game: Arc::clone(&shared),
        };
        Self {
            views: (0..PLACES).map(view).collect(),
            shared,
            host,
        }
    }

    /// The tick begins on this thread.
    ///
    /// # Safety
    /// As for [`Invoker::enter`].
    pub unsafe fn enter(&self) {
        let state = &mut *self.shared.state();
        // SAFETY: the caller is in the detour of the carrier.
        unsafe { state.invoker.enter() };
        state.tick += 1;
        state.left = state.leaving.len();
        state.entities.next_tick();
        state.spawner.next_tick();
    }

    /// The tick ends.
    pub fn leave(&self) {
        self.shared.state().invoker.leave();
    }

    /// Asks for an entity. `spawn_status` tells when it is there.
    pub fn spawn(&self, request: SpawnRequest) -> Result<SpawnId> {
        check_position(request.position)?;
        check_heading(request.heading)?;
        // The game has 64-bit keys, and the reference types them as 32. A cut one names no model, or
        // another one.
        if request.model.0 >> 32 == 0 {
            return Err(Error::InvalidArgument("a model key without its upper half"));
        }
        let state = &mut *self.shared.state();
        // Each needs a place when it is there, and the first one is for the local ped.
        let has_place = state.entities.len() + state.spawner.len() + 1 < PLACES;
        let id = has_place.then(|| state.spawner.spawn(request)).flatten();
        id.ok_or(Error::NotReady("room for another entity"))
    }

    /// How many polls this tick has to do: holding the world, and the spawns with a step.
    pub fn waiting_spawns(&self) -> usize {
        let state = self.shared.state();
        usize::from(state.hold.is_due) + state.spawner.waiting()
    }

    /// The next of them does it. Holding the world goes first, so that no spawn keeps it waiting.
    pub fn step_spawn(&self) {
        let state = &mut *self.shared.state();
        if std::mem::take(&mut state.hold.is_due) {
            state.hold_world();
        } else if let Some((kind, entity)) = state.spawner.step_next(&mut state.invoker) {
            state.entities.add(kind, entity);
        }
    }

    /// How many deleted entities have to be looked at in this tick.
    pub fn waiting_deletes(&self) -> usize {
        self.shared.state().left
    }

    /// Tells the game to take the next of them away, or looks whether it did.
    pub fn step_delete(&self) {
        let state = &mut *self.shared.state();
        state.left = state.left.saturating_sub(1);
        let Some(mut leaving) = state.leaving.pop_front() else {
            return;
        };
        let entity = leaving.entity;
        let result = match leaving.told {
            None => {
                leaving.told = Some(state.tick);
                state.invoker.delete(entity).map(|()| true)
            }
            Some(_) => state.invoker.exists(entity),
        };
        match result {
            Ok(false) => tracing::debug!(?entity, "deleted"),
            Ok(true)
                if leaving
                    .told
                    .is_some_and(|told| state.tick - told < FAREWELL) =>
            {
                state.leaving.push_back(leaving);
            }
            // The handle may be that of another entity by now, so it is not deleted again.
            Ok(true) => tracing::warn!(?entity, "a deleted entity is still there, and stays"),
            Err(error) => tracing::warn!(?entity, %error, "not deleted"),
        }
    }

    fn view(&self, entity: EntityHandle, of: EntityKind) -> Result<&View<P>> {
        let state = &mut *self.shared.state();
        let (place, kind) = state.entities.find(&mut state.invoker, entity)?;
        if kind != of {
            return Err(Error::InvalidArgument("an entity of the other kind"));
        }
        Ok(&self.views[place])
    }
}

impl<P: Process> State<P> {
    fn hold_world(&mut self) {
        let frame = self.hold.frames;
        self.hold.frames += 1;
        let weather = self.hold.weather;
        let values = SlotValues {
            weather: weather.unwrap_or_default(),
            ..SlotValues::default()
        };
        let weather = weather.map(|_| Slot::SetWeather);
        for slot in Slot::SUPPRESSION.into_iter().chain(weather) {
            match self.invoker.fill_slot(slot, values, Some(frame)) {
                // Whoever asked was told about the slots this build does not have.
                Ok(()) | Err(crate::Error::NotInBuild { .. }) => {}
                Err(error) => tracing::debug!(slot = slot.name(), %error, "not held"),
            }
        }
    }
}

impl<P: Process> Game for Gta6Game<P> {
    fn world(&self) -> &dyn World {
        self
    }

    fn player(&self) -> Result<&dyn Player> {
        local_ped(&mut self.shared.state().invoker)?;
        Ok(self)
    }

    fn input(&self) -> &dyn Input {
        &*self.host.input
    }

    fn camera(&self) -> &dyn Camera {
        self
    }

    fn tick(&self) -> &dyn Tick {
        &*self.host.tick
    }

    fn frame(&self) -> &dyn Frame {
        &*self.host.frame
    }
}

impl<P: Process> World for Gta6Game<P> {
    fn entity(&self, handle: EntityHandle) -> Option<EntityKind> {
        let state = &mut *self.shared.state();
        let found = state.entities.find(&mut state.invoker, handle);
        found.ok().map(|(_, kind)| kind)
    }

    fn ped(&self, handle: EntityHandle) -> Result<&dyn Ped> {
        Ok(self.view(handle, EntityKind::Ped)?)
    }

    fn vehicle(&self, handle: EntityHandle) -> Result<&dyn Vehicle> {
        Ok(self.view(handle, EntityKind::Vehicle)?)
    }

    fn request_model(&self, model: ModelKey) -> Result<()> {
        Ok(self.shared.state().invoker.request_model(model)?)
    }

    fn spawn_ped(&self, request: PedRequest) -> Result<SpawnId> {
        let PedRequest {
            model,
            position,
            heading,
        } = request;
        self.spawn(SpawnRequest {
            kind: EntityKind::Ped,
            model,
            position,
            heading,
        })
    }

    fn spawn_vehicle(&self, request: VehicleRequest) -> Result<SpawnId> {
        let VehicleRequest {
            model,
            position,
            heading,
        } = request;
        self.spawn(SpawnRequest {
            kind: EntityKind::Vehicle,
            model,
            position,
            heading,
        })
    }

    fn spawn_status(&self, id: SpawnId) -> SpawnStatus {
        self.shared.state().spawner.status(id)
    }

    /// From now on nobody knows the entity. It leaves the world in this tick or a later one.
    fn delete(&self, handle: EntityHandle) -> Result<()> {
        let state = &mut *self.shared.state();
        let (place, _) = state.entities.find(&mut state.invoker, handle)?;
        state.entities.remove(place);
        state.leaving.push_back(Leaving {
            entity: handle,
            told: None,
        });
        state.left += 1;
        Ok(())
    }

    /// For this frame, in its polls. What this build can do is done also when the error names a
    /// slot it cannot.
    fn suppress_single_player_state(&self) -> Result<()> {
        let state = &mut *self.shared.state();
        state.hold.is_due = true;
        let natives = state.invoker.natives();
        let mut slots = Slot::SUPPRESSION.into_iter();
        match slots.find(|slot| natives.slot(*slot).is_err()) {
            Some(slot) => Err(not_measured(slot)),
            None => Ok(()),
        }
    }

    /// The game's clock runs on by itself: the caller sets it again as its own clock moves.
    fn set_time_of_day(&self, minute_of_day: u16) -> Result<()> {
        if minute_of_day >= 24 * 60 {
            return Err(Error::InvalidArgument("a minute past the end of the day"));
        }
        let values = SlotValues {
            hour: int((minute_of_day / 60).into()),
            minute: int((minute_of_day % 60).into()),
            ..SlotValues::default()
        };
        let invoker = &mut self.shared.state().invoker;
        Ok(invoker.fill_slot(Slot::SetTimeOfDay, values, None)?)
    }

    /// The game keeps the weather it was given until one of its scripts gives it another, so it is
    /// given again while the world is held.
    fn set_weather(&self, weather_index: u16) -> Result<()> {
        let state = &mut *self.shared.state();
        let invoker = &mut state.invoker;
        invoker.natives().slot(Slot::SetWeather)?;
        let weather = match invoker.natives().weather.get(&weather_index) {
            Some(Some(weather)) => *weather,
            Some(None) => return Err(not_measured(Slot::SetWeather)),
            None => return Err(Error::InvalidArgument("a weather this build does not name")),
        };
        let values = SlotValues {
            weather,
            ..SlotValues::default()
        };
        invoker.fill_slot(Slot::SetWeather, values, None)?;
        state.hold.weather = Some(weather);
        Ok(())
    }
}

fn not_measured(slot: Slot) -> Error {
    Error::NotInBuild {
        native: slot.name(),
    }
}

fn local_ped<P: Process>(invoker: &mut Invoker<P>) -> Result<EntityHandle> {
    invoker
        .player_ped()?
        .ok_or(Error::NotReady("the local ped"))
}

impl<P: Process> Player for Gta6Game<P> {
    fn ped(&self) -> Result<EntityHandle> {
        local_ped(&mut self.shared.state().invoker)
    }

    fn state(&self) -> Result<PlayerState> {
        let invoker = &mut self.shared.state().invoker;
        let ped = local_ped(invoker)?;
        Ok(invoker.player_state(ped)?)
    }

    fn in_vehicle(&self) -> Result<Option<(EntityHandle, Seat)>> {
        let invoker = &mut self.shared.state().invoker;
        let ped = local_ped(invoker)?;
        Ok(invoker.seat_of(ped)?)
    }
}

impl<P: Process> Camera for Gta6Game<P> {
    fn position(&self) -> Result<Vec3> {
        Ok(self.shared.state().invoker.camera_coords()?)
    }

    fn forward(&self) -> Result<Vec3> {
        let rotation = self.shared.state().invoker.camera_rotation()?;
        Ok(camera::direction(rotation))
    }
}

#[cfg(test)]
mod tests;
