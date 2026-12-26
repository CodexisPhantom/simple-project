//! The `World` trait and the values its spawn methods exchange.

use crate::{EntityHandle, EntityKind, Heading, Ped, Result, Vec3, Vehicle};

/// A 64-bit model key, never truncated.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ModelKey(pub u64);

/// A handle to a spawn in flight.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SpawnId(pub u32);

/// The public state of a spawn in flight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpawnStatus {
    /// The spawn is still in flight.
    Pending,
    /// The entity exists; this is its handle.
    Done(EntityHandle),
    /// The spawn failed and will not complete.
    Failed,
}

/// A ped spawn request.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PedRequest {
    /// The model to spawn.
    pub model: ModelKey,
    /// Where the ped appears.
    pub position: Vec3,
    /// The ped's initial yaw heading.
    pub heading: Heading,
}

/// A vehicle spawn request.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VehicleRequest {
    /// The model to spawn.
    pub model: ModelKey,
    /// Where the vehicle appears.
    pub position: Vec3,
    /// The vehicle's initial yaw heading.
    pub heading: Heading,
}

/// The world around the local player: entity lookup, model availability,
/// entity creation, single-player suppression and environment.
pub trait World: Send + Sync {
    /// The kind of entity `handle` names, if it exists.
    fn entity(&self, handle: EntityHandle) -> Option<EntityKind>;
    /// The ped `handle` names.
    fn ped(&self, handle: EntityHandle) -> Result<&dyn Ped>;
    /// The vehicle `handle` names.
    fn vehicle(&self, handle: EntityHandle) -> Result<&dyn Vehicle>;
    /// Asks the game to load `model`.
    fn request_model(&self, model: ModelKey) -> Result<()>;
    /// Requests the asynchronous creation of a ped.
    fn spawn_ped(&self, request: PedRequest) -> Result<SpawnId>;
    /// Requests the asynchronous creation of a vehicle.
    fn spawn_vehicle(&self, request: VehicleRequest) -> Result<SpawnId>;
    /// Polls the state of a spawn started earlier.
    fn spawn_status(&self, id: SpawnId) -> SpawnStatus;
    /// Deletes the entity `handle` names.
    fn delete(&self, handle: EntityHandle) -> Result<()>;
    /// Suppresses ambient population, wanted level, story triggers and autosave, for one frame: it is
    /// called in every frame while connected, before anything is spawned, and
    /// [`Self::restore_single_player_state`] ends it.
    /// What an implementation can suppress is suppressed also when it returns an error for the rest.
    ///
    /// Returns [`crate::Error::NotInBuild`] until the suppression slots are measured.
    fn suppress_single_player_state(&self) -> Result<()>;
    /// Asks the game to load the ground at `at`. It loads it over the next frames.
    fn request_collision(&self, at: Vec3) -> Result<()>;
    /// Applies the server's time of day, in minutes since midnight.
    ///
    /// Returns [`crate::Error::NotInBuild`] until the environment slot is measured.
    fn set_time_of_day(&self, minute_of_day: u16) -> Result<()>;
    /// Applies the server's weather index.
    ///
    /// Returns [`crate::Error::NotInBuild`] until the environment slot is measured.
    fn set_weather(&self, weather_index: u16) -> Result<()>;
    /// Gives the player's own world back what the three calls above took from it, as far as it lasts.
    /// Called once when a session ends, however it ends.
    fn restore_single_player_state(&self);
}
