//! What a script does with the game (scripting.md §2.3, `entities`): the ids it knows, over the
//! handles of the game.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, Once, PoisonError};

use sixm_common::EntityId;
use sixm_game_api::{self as game_api, Entity, EntityHandle, Game, Heading, ModelKey, Vec3, World};
use sixm_resources::ConvarSet;
use sixm_scripting::api::{
    self, Caller, Convars, Entities, EntityKind, ErrorKind, HostError, HostResult, Players,
    SpawnRequest, SpawnStatus, SpawnTicket, Vector3,
};
use sixm_scripting::convar::ConvarView;
use sixm_security::ResourceId;

use super::pages::Pages;
use super::spawns::{Request, Spawns, Stage, delete};
use crate::ownership::{SEATS, seat_in_game};

/// Marks the id of what only this game has. The server never gives an index this high: its world
/// has room for 2,048 (networking.md §7.6).
const LOCAL: u32 = 1 << (EntityId::INDEX_BITS - 1);
/// Entities one resource may have in the game. The pool is the one of the game and of all players.
const MAX_OWNED: usize = 256;
/// Entities known by an id that no script made, such as cars of the game itself. Above this many
/// those that are gone are forgotten.
const MAX_MET: usize = 256;

/// What the scripts of a client reach: the interfaces the host does not serve itself.
pub(super) struct GameApi {
    game: Arc<dyn Game>,
    state: Mutex<State>,
    /// `None` while this client shows none.
    pages: Mutex<Option<Pages>>,
    pub(super) told_no_pages: Once,
}

#[derive(Default)]
struct State {
    /// What this build of the game has. `None` when it is not known.
    models: Option<Vec<ModelKey>>,
    /// The entities of the server.
    replicated: Vec<(EntityId, EntityHandle)>,
    local: BTreeMap<u32, Local>,
    /// How many local ids there were.
    made: u32,
    spawns: Spawns,
    /// Those the server replicates.
    convars: ConvarSet,
}

/// Something only this game has.
struct Local {
    handle: EntityHandle,
    /// The resource that made it, if one did.
    owner: Option<ResourceId>,
}

impl State {
    /// The id of `handle`, a new one when it has none.
    fn name(&mut self, world: &dyn World, handle: EntityHandle) -> u32 {
        let replicated = self.replicated.iter().find(|(_, it)| *it == handle);
        if let Some((entity, _)) = replicated {
            return entity.bits();
        }
        let mut local = self.local.iter();
        if let Some((&id, _)) = local.find(|(_, it)| it.handle == handle) {
            return id;
        }
        if self.count(None) >= MAX_MET {
            self.forget_gone(world);
        }
        self.add(handle, None)
    }

    fn add(&mut self, handle: EntityHandle, owner: Option<ResourceId>) -> u32 {
        // The number goes around the mark: its low bits below, the others in the generation.
        let low = self.made & (LOCAL - 1);
        let high = (self.made >> (EntityId::INDEX_BITS - 1)) << EntityId::INDEX_BITS;
        let id = high | LOCAL | low;
        self.made = self.made.wrapping_add(1);
        self.local.insert(id, Local { handle, owner });
        id
    }

    fn count(&self, owner: Option<ResourceId>) -> usize {
        let of_owner = self.local.values().filter(|it| it.owner == owner);
        of_owner.count()
    }

    fn forget_gone(&mut self, world: &dyn World) {
        self.local.retain(|_, it| world.entity(it.handle).is_some());
    }

    fn find(&self, entity: api::EntityId) -> HostResult<EntityHandle> {
        let id = u32::try_from(entity.0).ok();
        let handle = id.and_then(|id| match self.local.get(&id) {
            Some(local) => Some(local.handle),
            None => {
                let mut replicated = self.replicated.iter();
                let found = replicated.find(|(it, _)| it.bits() == id);
                found.map(|(_, handle)| *handle)
            }
        });
        handle.ok_or_else(|| absent(entity))
    }
}

fn absent(entity: api::EntityId) -> HostError {
    let why = format!("there is no entity {} in this game", entity.0);
    HostError::new(ErrorKind::NotFound, why)
}

fn refused(error: game_api::Error) -> HostError {
    let kind = match error {
        game_api::Error::NotInBuild { .. } => ErrorKind::UnknownNative,
        game_api::Error::NotReady(_) => ErrorKind::GameUnavailable,
        game_api::Error::UnknownEntity(_) => ErrorKind::NotFound,
        game_api::Error::InvalidArgument(_) => ErrorKind::InvalidArgument,
    };
    HostError::new(kind, error.to_string())
}

fn entity(world: &dyn World, handle: EntityHandle) -> game_api::Result<&dyn Entity> {
    match world.entity(handle) {
        Some(game_api::EntityKind::Ped) => Ok(world.ped(handle)?),
        Some(game_api::EntityKind::Vehicle) => Ok(world.vehicle(handle)?),
        None => Err(game_api::Error::UnknownEntity(handle)),
    }
}

/// A game may crash on a number that is none.
fn finite(name: &str, numbers: &[f32]) -> HostResult<()> {
    if numbers.iter().all(|number| number.is_finite()) {
        return Ok(());
    }
    let why = format!("{name}: expected finite numbers, got {numbers:?}");
    Err(HostError::new(ErrorKind::InvalidArgument, why))
}

fn from_script(name: &str, Vector3 { x, y, z }: Vector3) -> HostResult<Vec3> {
    finite(name, &[x, y, z])?;
    Ok(Vec3 { x, y, z })
}

fn to_script(Vec3 { x, y, z }: Vec3) -> Vector3 {
    Vector3 { x, y, z }
}

impl GameApi {
    pub fn new(game: Arc<dyn Game>) -> Self {
        Self {
            game,
            state: Mutex::default(),
            pages: Mutex::default(),
            told_no_pages: Once::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn pages(&self) -> MutexGuard<'_, Option<Pages>> {
        self.pages.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn allow_only(&self, models: impl IntoIterator<Item = ModelKey>) {
        self.state().models = Some(models.into_iter().collect());
    }

    /// Takes a replicated convar as the server has it now.
    pub fn hear_convar(&self, name: &str, value: Option<&str>) {
        let convars = &mut self.state().convars;
        let Some(value) = value else {
            return convars.remove(name);
        };
        // The same store as on the server, so that its bounds hold here too.
        if let Err(error) = convars.set(name, value, true, None) {
            tracing::warn!(%error, "a convar of the server is left out");
        }
    }

    /// The session is over, and what its server said goes with it.
    pub fn forget_convars(&self) {
        self.state().convars = ConvarSet::default();
    }

    /// Takes which entities of the server are in the game now. `None` is the ped of the player.
    pub fn follow(&self, known: impl Iterator<Item = (EntityId, Option<EntityHandle>)>) {
        let own = || self.game.player().and_then(|player| player.ped()).ok();
        let known = known.filter_map(|(entity, handle)| Some((entity, handle.or_else(own)?)));
        let replicated = &mut self.state().replicated;
        replicated.clear();
        replicated.extend(known);
    }

    /// Goes on with the spawns, and clears away what resources that stopped have left.
    pub fn advance(&self, is_running: impl Fn(ResourceId) -> bool) {
        let world = self.game.world();
        let State { local, spawns, .. } = &mut *self.state();
        spawns.keep_only(world, &is_running);
        local.retain(|_, it| {
            let is_left = it.owner.is_some_and(|owner| !is_running(owner));
            if is_left {
                delete(world, it.handle);
            }
            !is_left
        });
        spawns.advance(world);
    }

    /// Whether nothing a script made is in the game, or on its way there.
    pub fn is_clear(&self) -> bool {
        let state = self.state();
        state.spawns.is_empty() && state.local.values().all(|it| it.owner.is_none())
    }

    /// Does something with an entity a script knows.
    fn with<T>(
        &self,
        id: api::EntityId,
        work: impl FnOnce(&dyn Entity) -> game_api::Result<T>,
    ) -> HostResult<T> {
        let handle = self.state().find(id)?;
        let done = entity(self.game.world(), handle).and_then(work);
        done.map_err(|error| match error {
            // Its handle means nothing to a script.
            game_api::Error::UnknownEntity(_) => absent(id),
            error => refused(error),
        })
    }
}

impl Entities for GameApi {
    fn player_ped(&self, _: &Caller) -> HostResult<api::EntityId> {
        let ped = self.game.player().and_then(|player| player.ped());
        let id = self.state().name(self.game.world(), ped.map_err(refused)?);
        Ok(api::EntityId(id.into()))
    }

    fn player_position(&self, _: &Caller) -> HostResult<Vector3> {
        let state = self.game.player().and_then(|player| player.state());
        Ok(to_script(state.map_err(refused)?.position))
    }

    fn player_vehicle(&self, _: &Caller) -> HostResult<Option<api::EntityId>> {
        let vehicle = self.game.player().and_then(|player| player.in_vehicle());
        let vehicle = vehicle.map_err(refused)?;
        Ok(vehicle.map(|(handle, _)| {
            let id = self.state().name(self.game.world(), handle);
            api::EntityId(id.into())
        }))
    }

    fn coords(&self, _: &Caller, entity: api::EntityId) -> HostResult<Vector3> {
        self.with(entity, |it| it.position()).map(to_script)
    }

    /// One the server moves is back where the server has it in the next frame.
    fn set_coords(&self, _: &Caller, entity: api::EntityId, at: Vector3) -> HostResult<()> {
        let at = from_script("at", at)?;
        self.with(entity, |it| it.set_position(at))
    }

    fn heading(&self, _: &Caller, entity: api::EntityId) -> HostResult<f32> {
        self.with(entity, |it| it.heading()).map(|it| it.0)
    }

    fn set_heading(&self, _: &Caller, entity: api::EntityId, degrees: f32) -> HostResult<()> {
        finite("degrees", &[degrees])?;
        self.with(entity, |it| it.set_heading(Heading(degrees)))
    }

    fn velocity(&self, _: &Caller, entity: api::EntityId) -> HostResult<Vector3> {
        self.with(entity, |it| it.velocity()).map(to_script)
    }

    fn health(&self, _: &Caller, entity: api::EntityId) -> HostResult<f32> {
        self.with(entity, |it| it.health())
    }

    fn set_health(&self, _: &Caller, entity: api::EntityId, health: f32) -> HostResult<()> {
        finite("health", &[health])?;
        self.with(entity, |it| it.set_health(health))
    }

    fn put_in_vehicle(
        &self,
        _: &Caller,
        entity: api::EntityId,
        vehicle: api::EntityId,
        seat: u8,
    ) -> HostResult<()> {
        let seat = SEATS.get(usize::from(seat)).ok_or_else(|| {
            let why = format!("seat: expected 0 to {}, got {seat}", SEATS.len() - 1);
            HostError::new(ErrorKind::InvalidArgument, why)
        })?;
        let (ped, vehicle) = {
            let state = self.state();
            (state.find(entity)?, state.find(vehicle)?)
        };
        let ped = self.game.world().ped(ped);
        let put = ped.and_then(|ped| ped.put_in_vehicle(vehicle, seat_in_game(*seat)));
        put.map_err(refused)
    }

    fn spawn(&self, caller: &Caller, request: SpawnRequest) -> HostResult<SpawnTicket> {
        let position = from_script("request.at", request.at)?;
        finite("request.heading", &[request.heading])?;
        let model = ModelKey(request.model);
        let mut state = self.state();
        let models = state.models.as_ref();
        if !models.is_none_or(|models| models.contains(&model)) {
            let why = format!("request.model: this game has no {:#018x}", model.0);
            return Err(HostError::new(ErrorKind::NotFound, why));
        }
        let owner = caller.id();
        if state.count(Some(owner)) >= MAX_OWNED {
            state.forget_gone(self.game.world());
        }
        if state.count(Some(owner)) >= MAX_OWNED {
            let why = format!("{MAX_OWNED} entities of this resource are in the game");
            return Err(HostError::new(ErrorKind::BudgetExceeded, why));
        }
        let request = Request {
            kind: match request.kind {
                EntityKind::Ped => game_api::EntityKind::Ped,
                EntityKind::Vehicle => game_api::EntityKind::Vehicle,
            },
            model,
            position,
            heading: Heading(request.heading),
        };
        state.spawns.ask(owner, request).map(SpawnTicket)
    }

    fn get_spawn_status(&self, caller: &Caller, ticket: SpawnTicket) -> HostResult<SpawnStatus> {
        let mut state = self.state();
        match state.spawns.take(caller.id(), ticket.0) {
            Some(Stage::Pending) => Ok(SpawnStatus::Pending),
            Some(Stage::Ready(handle)) => {
                let id = state.add(handle, Some(caller.id()));
                Ok(SpawnStatus::Ready(id))
            }
            Some(Stage::Failed(why)) => Ok(SpawnStatus::Failed(why)),
            None => {
                let why = format!("no spawn of this resource has the ticket {}", ticket.0);
                Err(HostError::new(ErrorKind::NotFound, why))
            }
        }
    }

    fn delete(&self, _: &Caller, entity: api::EntityId) -> HostResult<()> {
        let mut state = self.state();
        let handle = state.find(entity)?;
        let id = u32::try_from(entity.0).unwrap_or(u32::MAX);
        let is_made = |it: &Local| it.owner.is_some();
        if !state.local.get(&id).is_some_and(is_made) {
            let why = format!(
                "entity {id} is not of a script of this client; a server script deletes those of \
                 the server"
            );
            return Err(HostError::new(ErrorKind::InvalidArgument, why));
        }
        state.local.remove(&id);
        self.game
            .world()
            .delete(handle)
            .map_err(|error| match error {
                game_api::Error::UnknownEntity(_) => absent(entity),
                error => refused(error),
            })
    }
}

impl Convars for GameApi {
    fn get(&self, caller: &Caller, name: &str) -> HostResult<Option<String>> {
        let state = self.state();
        let value = ConvarView::of(caller).get(&state.convars, name);
        Ok(value.map(str::to_owned))
    }

    fn get_int(&self, caller: &Caller, name: &str, default: i64) -> HostResult<i64> {
        Ok(ConvarView::of(caller).get_int(&self.state().convars, name, default))
    }
}
impl Players for GameApi {}
