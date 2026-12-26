//! The vehicles and people scripts make, read and remove (networking.md §7.6, §7.7). The world is
//! lent to the API while the scripts run, so a script has its answer at once.
//!
//! Nothing moves or heals them: the game of a player simulates what it holds, and there is no way
//! yet to tell it another place (networking.md open question 16).

use sixm_common::EntityId as Entity;
use sixm_proto::CreateDenyReason;
use sixm_scripting::api::{
    Caller, CreateRequest, Entities, EntityId, EntityKind, ErrorKind, HostError, HostResult,
    PlayerId, ServerEntities, Vector3,
};
use sixm_security::ResourceId;
use sixm_sync::{Creation, Creator};
use sixm_world::{EntityKind as Kind, MAX_ENTITIES, World};

use super::{Api, State};

impl Api {
    /// Swaps the world of the server with the one the scripts see: before they run, and after.
    pub fn lend(&self, world: &mut World) {
        std::mem::swap(&mut self.state().world, world);
    }

    /// Lets scripts make entities, under the rules of `creator`.
    pub fn create_with(&self, creator: Creator) {
        let mut state = self.state();
        state.creator = Some(creator);
        state.made.reserve(MAX_ENTITIES);
    }

    /// Removes what belongs to resources that do not run any more.
    pub fn sweep_entities(&self, runs: impl Fn(ResourceId) -> bool) {
        let mut state = self.state();
        let State { world, made, .. } = &mut *state;
        made.retain(|&(entity, by)| {
            let stays = runs(by) && world.is_live(entity);
            if !stays {
                remove(world, entity);
            }
            stays
        });
    }

    fn read<T>(&self, id: EntityId, of: impl FnOnce(&World, Entity) -> Option<T>) -> HostResult<T> {
        let state = self.state();
        let entity = live(&state.world, id)?;
        of(&state.world, entity).ok_or_else(|| no_entity(id))
    }

    fn ped(&self, player: PlayerId) -> HostResult<Entity> {
        let state = self.state();
        let ped = state.player(player)?.ped;
        ped.filter(|&ped| state.world.is_live(ped))
            .ok_or_else(|| HostError::new(ErrorKind::NotFound, "that player has no ped"))
    }
}

/// Takes `entity` out of the world, and whoever sits in it out of it first.
fn remove(world: &mut World, entity: Entity) {
    loop {
        let rider = world
            .entities()
            .find(|&it| world.attached_to(it) == Some(entity));
        if rider.is_none_or(|rider| world.detach(rider).is_err()) {
            break;
        }
    }
    world.despawn(entity);
}

/// The entity of the world that a script means.
fn live(world: &World, id: EntityId) -> HostResult<Entity> {
    let entity = u32::try_from(id.0).ok().map(Entity::from_bits);
    let entity = entity.filter(|&it| world.is_live(it));
    entity.ok_or_else(|| no_entity(id))
}

fn no_entity(id: EntityId) -> HostError {
    HostError::new(ErrorKind::NotFound, format!("there is no entity {}", id.0))
}

fn script_id(entity: Entity) -> EntityId {
    EntityId(entity.bits().into())
}

fn vector([x, y, z]: [f32; 3]) -> Vector3 {
    Vector3 { x, y, z }
}

/// Why nothing was made, for whoever wrote the script.
fn refused(reason: CreateDenyReason, model: &str, bucket: u16) -> HostError {
    let (kind, why) = match reason {
        CreateDenyReason::ModelNotAllowed => (
            ErrorKind::InvalidArgument,
            format!("`{model}` is not a model the server may create"),
        ),
        CreateDenyReason::OutOfBounds => (
            ErrorKind::InvalidArgument,
            "the place or the heading is outside the world".to_owned(),
        ),
        _ => (
            ErrorKind::BudgetExceeded,
            format!(
                "routing bucket {bucket} is full (max_vehicles_per_bucket and \
                 max_server_peds_per_bucket of [net]), or the world has {MAX_ENTITIES} entities"
            ),
        ),
    };
    HostError::new(kind, why)
}

impl Entities for Api {
    fn coords(&self, _: &Caller, id: EntityId) -> HostResult<Vector3> {
        self.read(id, |world, it| world.position(it).map(vector))
    }

    fn velocity(&self, _: &Caller, id: EntityId) -> HostResult<Vector3> {
        self.read(id, |world, it| world.velocity(it).map(vector))
    }

    fn heading(&self, _: &Caller, id: EntityId) -> HostResult<f32> {
        self.read(id, |world, it| {
            let [yaw, ..] = world.rotation(it)?;
            Some(yaw.to_degrees().rem_euclid(360.0))
        })
    }

    fn health(&self, _: &Caller, id: EntityId) -> HostResult<f32> {
        self.read(id, |world, it| world.health(it).map(f32::from))
    }
}

impl ServerEntities for Api {
    fn create(&self, caller: &Caller, request: CreateRequest) -> HostResult<EntityId> {
        let bucket = u16::try_from(request.bucket.unwrap_or(0)).map_err(|_| {
            HostError::new(
                ErrorKind::InvalidArgument,
                "a routing bucket goes up to 65535",
            )
        })?;
        let kind = match request.kind {
            EntityKind::Ped => Kind::Ped,
            EntityKind::Vehicle => Kind::Vehicle,
        };
        let mut state = self.state();
        let State {
            world,
            creator,
            made,
            ..
        } = &mut *state;
        let creator = creator
            .as_mut()
            .ok_or_else(|| HostError::new(ErrorKind::NotFound, "this server makes no entities"))?;
        let Vector3 { x, y, z } = request.at;
        let created = creator.model_id(&request.model).and_then(|model| {
            let creation = Creation {
                kind,
                model,
                position: [x, y, z],
                heading: request.heading.to_radians(),
                bucket,
            };
            creator.create(world, &creation)
        });
        let entity = created.map_err(|reason| refused(reason, &request.model, bucket))?;
        made.push((entity, caller.id()));
        Ok(script_id(entity))
    }

    fn delete(&self, caller: &Caller, id: EntityId) -> HostResult<()> {
        let mut state = self.state();
        let State { world, made, .. } = &mut *state;
        let entity = live(world, id)?;
        let mine = made
            .iter()
            .position(|&(it, by)| it == entity && by == caller.id());
        let Some(at) = mine else {
            let why = "a resource removes only what it made";
            return Err(HostError::new(ErrorKind::CapabilityDenied, why));
        };
        made.swap_remove(at);
        remove(world, entity);
        Ok(())
    }

    fn player_ped(&self, _: &Caller, player: PlayerId) -> HostResult<EntityId> {
        self.ped(player).map(script_id)
    }

    fn player_vehicle(&self, _: &Caller, player: PlayerId) -> HostResult<Option<EntityId>> {
        let ped = self.ped(player)?;
        Ok(self.state().world.attached_to(ped).map(script_id))
    }
}
