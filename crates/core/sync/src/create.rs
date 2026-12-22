//! Which entities may be created, apart from the peds of players (networking.md §7.6, ADR-0031).
//!
//! The server is the only creator. Whatever asks for an entity, the config or a client, passes the
//! same checks, all of them before the world gives out an id.

use sixm_common::{ClientId, EntityId, Tick};
use sixm_proto::control::EntityKind as WireKind;
use sixm_proto::{ControlMessage, CreateDenyReason};
use sixm_telemetry::metrics::Counter;
use sixm_world::{EntityKind, MAX_ENTITIES, PlayerRecord, World};

use crate::config::CreateConfig;
use crate::ownership::Notice;
use crate::snapshot::is_encodable;

/// The models that may be created: those the build data of the server names, less the ones the
/// operator left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelList {
    models: Vec<(String, u64)>,
}

impl ModelList {
    /// The models of `build_data`, or only those also in `allowed` when the operator has a list.
    pub fn new(
        build_data: impl IntoIterator<Item = (String, u64)>,
        allowed: Option<&[String]>,
    ) -> Self {
        let is_allowed = |name: &String| allowed.is_none_or(|allowed| allowed.contains(name));
        Self {
            models: build_data
                .into_iter()
                .filter(|(name, _)| is_allowed(name))
                .collect(),
        }
    }

    fn id(&self, name: &str) -> Option<u64> {
        let named = self.models.iter().find(|(model, _)| model == name);
        named.map(|&(_, id)| id)
    }

    fn contains(&self, id: u64) -> bool {
        self.models.iter().any(|&(_, model)| model == id)
    }
}

/// An entity to create.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Creation {
    /// Ped or vehicle. There are no replicated objects.
    pub kind: EntityKind,
    /// Model id.
    pub model: u64,
    /// Absolute position in metres.
    pub position: [f32; 3],
    /// Heading in radians.
    pub heading: f32,
    /// Routing bucket.
    pub bucket: u16,
}

/// One creation a client asked for.
#[derive(Clone, Copy, Debug)]
struct Requested {
    client: ClientId,
    entity: EntityId,
    at: Tick,
}

/// Creates entities, within the bounds of [`CreateConfig`]. A refusal allocates nothing.
#[derive(Debug)]
pub struct Creator {
    config: CreateConfig,
    models: ModelList,
    requested: Vec<Requested>,
    denied: Counter,
    spawned: Counter,
}

impl Creator {
    /// `denied` and `spawned` count the refusals and the entities.
    pub fn new(config: CreateConfig, models: ModelList, denied: Counter, spawned: Counter) -> Self {
        Self {
            config,
            models,
            requested: Vec::with_capacity(MAX_ENTITIES),
            denied,
            spawned,
        }
    }

    /// The id of the model called `name`. Asking for one that may not be created is a denied
    /// creation.
    pub fn model_id(&self, name: &str) -> Result<u64, CreateDenyReason> {
        let id = self.models.id(name);
        if id.is_none() {
            self.denied.add(1);
        }
        id.ok_or(CreateDenyReason::ModelNotAllowed)
    }

    /// Creates an entity for the server itself: its config, and later its scripts. The server
    /// holds it until a client claims it.
    pub fn create(
        &mut self,
        world: &mut World,
        creation: &Creation,
    ) -> Result<EntityId, CreateDenyReason> {
        let created = self.try_create(world, creation);
        self.count(created)
    }

    /// Answers an `EntityCreateRequest` of the player `record`. The entity is in the bucket of
    /// the player and belongs to the server, like any other. A refusal goes to that client only.
    pub fn request(
        &mut self,
        world: &mut World,
        record: &PlayerRecord,
        request: &Creation,
        now: Tick,
        out: &mut Vec<Notice>,
    ) -> Option<EntityId> {
        let client = record.client;
        let creation = Creation {
            bucket: record.bucket,
            ..*request
        };
        let created = self
            .may_request(world, client, now)
            .and_then(|()| self.try_create(world, &creation));
        match self.count(created) {
            Ok(entity) => {
                self.requested.push(Requested {
                    client,
                    entity,
                    at: now,
                });
                Some(entity)
            }
            Err(reason) => {
                out.push(Notice {
                    client,
                    message: ControlMessage::EntityCreateDenied { reason },
                });
                None
            }
        }
    }

    /// Forgets what `client` created. Its entities stay, but its id may go to another player.
    pub fn forget(&mut self, client: ClientId) {
        self.requested
            .retain(|requested| requested.client != client);
    }

    fn may_request(
        &mut self,
        world: &World,
        client: ClientId,
        now: Tick,
    ) -> Result<(), CreateDenyReason> {
        if !self.config.allow_client_create {
            return Err(CreateDenyReason::Disabled);
        }
        let interval = self.config.client_interval_ticks;
        let is_recent = |requested: &Requested| now < requested.at.wrapping_add(interval);
        self.requested
            .retain(|requested| world.is_live(requested.entity) || is_recent(requested));

        let mut alive = 0;
        for requested in self.requested.iter().filter(|other| other.client == client) {
            if is_recent(requested) {
                return Err(CreateDenyReason::RateLimited);
            }
            alive += 1;
        }
        if alive >= self.config.alive_per_client {
            return Err(CreateDenyReason::CapReached);
        }
        Ok(())
    }

    fn try_create(
        &self,
        world: &mut World,
        creation: &Creation,
    ) -> Result<EntityId, CreateDenyReason> {
        let Creation {
            kind,
            model,
            position,
            heading,
            bucket,
        } = *creation;
        if !self.models.contains(model) {
            return Err(CreateDenyReason::ModelNotAllowed);
        }
        if !is_encodable(position) || !heading.is_finite() {
            return Err(CreateDenyReason::OutOfBounds);
        }
        let limit = match kind {
            EntityKind::Ped => self.config.peds_per_bucket,
            EntityKind::Vehicle => self.config.vehicles_per_bucket,
        };
        if count_created(world, kind, bucket) >= limit {
            return Err(CreateDenyReason::CapReached);
        }
        // Everything else it could refuse was checked above: what is left is the world's own cap.
        world
            .spawn(kind, model, position, heading, bucket)
            .map_err(|_| CreateDenyReason::CapReached)
    }

    fn count(
        &self,
        created: Result<EntityId, CreateDenyReason>,
    ) -> Result<EntityId, CreateDenyReason> {
        match created {
            Ok(_) => self.spawned.add(1),
            Err(_) => self.denied.add(1),
        }
        created
    }
}

/// The entities of `kind` in `bucket` that are not the ped of a player.
fn count_created(world: &World, kind: EntityKind, bucket: u16) -> usize {
    world
        .entities()
        .filter(|&entity| {
            world.kind(entity) == Some(kind)
                && world.bucket(entity) == Some(bucket)
                && world.player(entity).is_none()
        })
        .count()
}

/// The kind a message names, as the world has it.
pub fn kind_from_wire(kind: WireKind) -> EntityKind {
    match kind {
        WireKind::Ped => EntityKind::Ped,
        WireKind::Vehicle => EntityKind::Vehicle,
    }
}

/// The kind of an entity, as messages name it.
pub(crate) fn kind_to_wire(kind: EntityKind) -> WireKind {
    match kind {
        EntityKind::Ped => WireKind::Ped,
        EntityKind::Vehicle => WireKind::Vehicle,
    }
}
