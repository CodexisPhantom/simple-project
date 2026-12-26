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
use crate::invoker::{Invoker, SlotValues, When};
use crate::natives::Native;
use crate::raw::Process;
use crate::saves::SaveHold;
use crate::spawn::{SpawnRequest, Spawner};

/// The wanted cap of the game, where it cannot be told.
const STARS: i32 = 5;
/// Ticks in which a deleted entity has to be gone (initial).
const FAREWELL: u64 = 60;
/// How often a held save is asked for before it is dropped: ten seconds at 60 frames a second, as
/// ViceHook gives it. The game's scripts ask again.
const SAVE_TRIES: u32 = 600;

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
    saves: Arc<SaveHold>,
    /// The tick in which the world was given back or a held save was asked for.
    save_tick: u64,
    /// How often the game did not take the held save that is next.
    save_tries: u32,
}

/// What the game is held to, and what it had before. Its scripts give the game their own back now and
/// then, and some of it lasts one frame anyway, so the calls are made again for as long as the client
/// keeps asking. When the client gives the world back, what lasts is set as it was.
#[derive(Default)]
struct Hold {
    /// The world was asked to be empty, and this was not done yet.
    is_due: bool,
    /// It is to be given back.
    is_ending: bool,
    /// A call that failed was written to the log.
    is_reported: bool,
    /// Frames in which it was held.
    frames: u64,
    /// The weather the game was given last.
    weather: Option<Cell>,
    /// The wanted cap to set again.
    max_wanted: Option<Cell>,
    /// Hour and minute of the clock before the server's.
    clock: Option<(Cell, Cell)>,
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
                saves: Arc::default(),
                save_tick: 0,
                save_tries: 0,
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

    /// The same, in a game whose saves `saves` holds while the world is held.
    #[must_use]
    pub fn with_saves(self, saves: Arc<SaveHold>) -> Self {
        self.shared.state().saves = saves;
        self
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
        usize::from(state.hold.is_due || state.hold.is_ending)
            + usize::from(state.has_save_to_make())
            + state.spawner.waiting()
    }

    /// The next of them does it. Holding the world goes first, so that no spawn keeps it waiting.
    pub fn step_spawn(&self) {
        let state = &mut *self.shared.state();
        if std::mem::take(&mut state.hold.is_ending) {
            state.release_world();
        } else if std::mem::take(&mut state.hold.is_due) {
            state.hold_world();
        } else if state.has_save_to_make() {
            state.make_held_save();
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
        // Read before it is first set. A cap that cannot be read is not touched, and 0 is taken for
        // none, as ViceMenu takes it.
        if self.hold.max_wanted.is_none() {
            match self.invoker.max_wanted_level() {
                Ok(cap) => self.hold.max_wanted = Some(int(if cap > 0 { cap } else { STARS })),
                Err(error) => self.report(Slot::WantedLevel, &error),
            }
        }
        let weather = self.hold.weather;
        let values = SlotValues {
            weather: weather.unwrap_or_default(),
            ..SlotValues::default()
        };
        let weather = weather.map(|_| Slot::SetWeather);
        for slot in Slot::SUPPRESSION.into_iter().chain(weather) {
            if slot != Slot::WantedLevel || self.hold.max_wanted.is_some() {
                self.fill_held(slot, values, When::Held(frame));
            }
        }
    }

    /// What lasts is set as it was before this session.
    fn release_world(&mut self) {
        let Hold {
            weather,
            max_wanted,
            clock,
            ..
        } = std::mem::take(&mut self.hold);
        let (hour, minute) = clock.unwrap_or_default();
        let values = SlotValues {
            hour,
            minute,
            max_wanted: max_wanted.unwrap_or_default(),
            ..SlotValues::default()
        };
        for slot in Slot::SUPPRESSION {
            if slot != Slot::WantedLevel || max_wanted.is_some() {
                self.fill_held(slot, values, When::Released);
            }
        }
        if weather.is_some() {
            self.fill_held(Slot::SetWeather, values, When::Released);
        }
        if clock.is_some() {
            self.fill_held(Slot::SetTimeOfDay, values, When::Released);
        }
        // Only now: a save made before would keep what the server set.
        self.saves.let_go();
        self.save_tick = self.tick;
    }

    /// Whether a save that was held is to be asked for in this poll: not before the player is
    /// back in their own world, and once in a tick.
    fn has_save_to_make(&self) -> bool {
        !self.saves.is_held()
            && self.save_tick < self.tick
            && self.leaving.is_empty()
            && self.saves.next_asked().is_some()
    }

    fn make_held_save(&mut self) {
        let Some(save) = self.saves.next_asked() else {
            return;
        };
        self.save_tick = self.tick;
        match self.invoker.ask_for_save(save) {
            Ok(true) => {
                tracing::info!(?save, "the save the game asked for is made now");
                self.saves.made(save);
                self.save_tries = 0;
            }
            refused => {
                self.save_tries += 1;
                if self.save_tries >= SAVE_TRIES {
                    tracing::warn!(?refused, "the game takes no held save: dropped");
                    self.saves.drop_asked();
                    self.save_tries = 0;
                }
            }
        }
    }

    fn fill_held(&mut self, slot: Slot, values: SlotValues, when: When) {
        if let Err(error) = self.invoker.fill_slot(slot, values, when) {
            self.report(slot, &error);
        }
    }

    /// One line per session, not one per frame.
    fn report(&mut self, slot: Slot, error: &crate::Error) {
        // Whoever asked was told about the slots this build does not have.
        let known = matches!(error, crate::Error::NotInBuild { .. });
        if !known && !std::mem::replace(&mut self.hold.is_reported, true) {
            tracing::warn!(slot = slot.name(), %error, "not held");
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

    fn request_collision(&self, at: Vec3) -> Result<()> {
        check_position(at)?;
        Ok(self.shared.state().invoker.request_collision(at)?)
    }

    /// For this frame, in its polls. What this build can do is done also when the error names a
    /// slot it cannot.
    fn suppress_single_player_state(&self) -> Result<()> {
        let state = &mut *self.shared.state();
        (state.hold.is_due, state.hold.is_ending) = (true, false);
        // At once, not in the next poll: the game may ask before that.
        state.saves.hold();
        let is_saving_held = state.saves.is_complete();
        let natives = state.invoker.natives();
        let mut slots = Slot::SUPPRESSION.into_iter();
        let missing = slots.find(|&slot| {
            // Nobody may set a cap that cannot be read back.
            let unread =
                slot == Slot::WantedLevel && natives.get(Native::GetMaxWantedLevel).is_err();
            // Saves are held by detours, not by calls of a slot.
            let is_detoured = slot == Slot::Autosave && is_saving_held;
            unread || (!is_detoured && natives.slot(slot).is_err())
        });
        missing.map_or(Ok(()), |slot| Err(not_measured(slot)))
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
        let state = &mut *self.shared.state();
        state.invoker.natives().slot(Slot::SetTimeOfDay)?;
        // Read before it is first set: a clock that cannot be read back is left alone.
        let before = match state.hold.clock {
            Some(before) => before,
            None => {
                let (hour, minute) = state.invoker.clock()?;
                (int(hour), int(minute))
            }
        };
        state
            .invoker
            .fill_slot(Slot::SetTimeOfDay, values, When::Asked)?;
        state.hold.clock = Some(before);
        Ok(())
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
        invoker.fill_slot(Slot::SetWeather, values, When::Asked)?;
        state.hold.weather = Some(weather);
        Ok(())
    }

    /// In the polls of the next tick that gets there.
    fn restore_single_player_state(&self) {
        let hold = &mut self.shared.state().hold;
        (hold.is_due, hold.is_ending) = (false, true);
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
