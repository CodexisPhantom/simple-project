//! The entities scripts make: asked for, made by the game, and cleared away with their resource.

use std::collections::BTreeMap;

use sixm_game_api::{
    EntityHandle, EntityKind, Heading, ModelKey, PedRequest, SpawnId, SpawnStatus, Vec3,
    VehicleRequest, World,
};
use sixm_scripting::api::{ErrorKind, HostError, HostResult};
use sixm_security::ResourceId;

/// Spawns the game works on at once for scripts. The entities of the other players come first.
const IN_FLIGHT: usize = 2;
/// Spawns one resource may wait for.
const MAX_WAITING: usize = 64;

/// What a script wants.
#[derive(Clone, Copy, Debug)]
pub(super) struct Request {
    pub kind: EntityKind,
    pub model: ModelKey,
    pub position: Vec3,
    pub heading: Heading,
}

/// How far a spawn is.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Stage {
    /// In line, or in the game's hands.
    Pending,
    Ready(EntityHandle),
    Failed(String),
}

#[derive(Debug)]
struct Spawn {
    owner: ResourceId,
    request: Request,
    /// What the game calls it, once it was asked.
    asked: Option<SpawnId>,
    stage: Stage,
}

/// The spawns of all resources, oldest first.
#[derive(Debug, Default)]
pub(super) struct Spawns {
    all: BTreeMap<u32, Spawn>,
    last: u32,
    /// Those of resources that are gone. What comes of them is deleted.
    unwanted: Vec<SpawnId>,
}

impl Spawns {
    /// Puts a request in line, and gives its ticket.
    pub fn ask(&mut self, owner: ResourceId, request: Request) -> HostResult<u32> {
        let waiting = self.all.values().filter(|it| it.owner == owner).count();
        if waiting >= MAX_WAITING {
            let why = format!("{MAX_WAITING} spawns are on their way");
            return Err(HostError::new(ErrorKind::BudgetExceeded, why));
        }
        self.last = self.last.wrapping_add(1);
        let spawn = Spawn {
            owner,
            request,
            asked: None,
            stage: Stage::Pending,
        };
        self.all.insert(self.last, spawn);
        Ok(self.last)
    }

    /// How far the spawn of a ticket is. Once it is over, the ticket is too.
    pub fn take(&mut self, owner: ResourceId, ticket: u32) -> Option<Stage> {
        let spawn = self.all.get(&ticket).filter(|it| it.owner == owner)?;
        let stage = spawn.stage.clone();
        if stage != Stage::Pending {
            self.all.remove(&ticket);
        }
        Some(stage)
    }

    /// Asks the game how far it is, and hands it what is next in line.
    pub fn advance(&mut self, world: &dyn World) {
        self.unwanted.retain(|&id| match world.spawn_status(id) {
            SpawnStatus::Pending => true,
            SpawnStatus::Done(handle) => {
                delete(world, handle);
                false
            }
            SpawnStatus::Failed => false,
        });
        let mut in_flight = self.unwanted.len();
        for spawn in self.all.values_mut() {
            if spawn.stage != Stage::Pending {
                continue;
            }
            let Some(id) = spawn.asked else {
                if in_flight < IN_FLIGHT {
                    match request(world, &spawn.request) {
                        Ok(id) => {
                            spawn.asked = Some(id);
                            in_flight += 1;
                        }
                        Err(error) => spawn.stage = Stage::Failed(error.to_string()),
                    }
                }
                continue;
            };
            match world.spawn_status(id) {
                SpawnStatus::Pending => in_flight += 1,
                SpawnStatus::Done(handle) => spawn.stage = Stage::Ready(handle),
                SpawnStatus::Failed => {
                    spawn.stage = Stage::Failed("the game did not make it".to_owned());
                }
            }
        }
    }

    /// Whether no spawn is on its way.
    pub fn is_empty(&self) -> bool {
        self.all.is_empty() && self.unwanted.is_empty()
    }

    /// Gives up the spawns of resources that do not run any more.
    pub fn keep_only(&mut self, world: &dyn World, is_running: impl Fn(ResourceId) -> bool) {
        let unwanted = &mut self.unwanted;
        self.all.retain(|_, spawn| {
            let keep = is_running(spawn.owner);
            match (&spawn.stage, spawn.asked) {
                _ if keep => {}
                (Stage::Ready(handle), _) => delete(world, *handle),
                (Stage::Pending, Some(id)) => unwanted.push(id),
                _ => {}
            }
            keep
        });
    }
}

fn request(world: &dyn World, request: &Request) -> sixm_game_api::Result<SpawnId> {
    let Request {
        kind,
        model,
        position,
        heading,
    } = *request;
    match kind {
        EntityKind::Ped => world.spawn_ped(PedRequest {
            model,
            position,
            heading,
        }),
        EntityKind::Vehicle => world.spawn_vehicle(VehicleRequest {
            model,
            position,
            heading,
        }),
    }
}

/// Takes something out of the game that a script made.
pub(super) fn delete(world: &dyn World, handle: EntityHandle) {
    // The game may have deleted it by itself.
    if let Err(error) = world.delete(handle) {
        tracing::debug!(%error, "an entity of a script is not deleted");
    }
}
