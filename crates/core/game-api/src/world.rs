//! The world around the local player: lookup, models, spawning, suppression
//! and environment.

use crate::entity::{EntityHandle, EntityKind};
use crate::error::{Error, Result};
use crate::geometry::{Heading, Vec3};
use crate::ped::Ped;
use crate::vehicle::Vehicle;

/// A 64-bit model key. Never truncated to 32 bits (game-adapter.md §9).
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModelKey(pub u64);

/// The identifier of one spawn request.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SpawnId(pub u64);

/// What a ped spawn request asks the game to create.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PedRequest {
    /// The model key.
    pub model: ModelKey,
    /// Where the ped appears.
    pub position: Vec3,
    /// The initial heading.
    pub heading: Heading,
}

/// What a vehicle spawn request asks the game to create.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VehicleRequest {
    /// The model key.
    pub model: ModelKey,
    /// Where the vehicle appears.
    pub position: Vec3,
    /// The initial heading.
    pub heading: Heading,
}

/// The state of a spawn request.
///
/// The variants present the polled state machine of game-adapter.md §14 at
/// the level core crates need; the intermediate phases are adapter detail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpawnStatus {
    /// Accepted and still in flight.
    Pending,
    /// Finished: the entity exists and the handle is valid.
    Done(EntityHandle),
    /// Failed and will not produce an entity.
    Failed(Error),
    /// No spawn with this id is known.
    Unknown,
}

/// The world around the local player.
pub trait World: Send + Sync {
    /// What kind of entity `handle` names, if it exists.
    fn entity(&self, handle: EntityHandle) -> Option<EntityKind>;
    /// The ped behind `handle`.
    fn ped(&self, handle: EntityHandle) -> Result<&dyn Ped>;
    /// The vehicle behind `handle`.
    fn vehicle(&self, handle: EntityHandle) -> Result<&dyn Vehicle>;
    /// Requests the model; the spawn machine waits for it to load.
    fn request_model(&self, model: ModelKey) -> Result<()>;
    /// Asks for a ped to be spawned and returns its spawn id.
    fn spawn_ped(&self, request: PedRequest) -> Result<SpawnId>;
    /// Asks for a vehicle to be spawned and returns its spawn id.
    fn spawn_vehicle(&self, request: VehicleRequest) -> Result<SpawnId>;
    /// The current state of a spawn request.
    fn spawn_status(&self, id: SpawnId) -> SpawnStatus;
    /// Deletes an entity.
    fn delete(&self, handle: EntityHandle) -> Result<()>;
    /// Suppresses ambient population, traffic, wanted level, story triggers
    /// and autosave while connected (game-adapter.md §14.1).
    ///
    /// Returns [`Error::NotInBuild`] while any suppression slot is unmeasured
    /// (M2-022).
    fn suppress_single_player_state(&self) -> Result<()>;
    /// Applies the server's minute of day (`0..1440`).
    ///
    /// Returns [`Error::NotInBuild`] while the environment slot is unmeasured
    /// (M2-023).
    fn set_time_of_day(&self, minute_of_day: u16) -> Result<()>;
    /// Applies the server's weather index.
    ///
    /// Returns [`Error::NotInBuild`] while the environment slot is unmeasured
    /// (M2-023).
    fn set_weather(&self, weather_index: u16) -> Result<()>;
}
