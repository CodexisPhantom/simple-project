//! The `Entity` trait and the handle that names anything in the world.

use crate::Result;

/// An opaque 16-byte entity handle: two words, all-zero meaning none.
///
/// The encoding is the adapter's concern; core crates only compare handles,
/// pass them back to [`crate::World`] and store them.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct EntityHandle {
    /// The first opaque word of the handle.
    pub a: u64,
    /// The second opaque word of the handle.
    pub b: u64,
}

/// What kind of thing an entity is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntityKind {
    /// A character.
    Ped,
    /// A drivable entity.
    Vehicle,
}

/// Anything with a position and a handle.
pub trait Entity: Send + Sync {
    /// The handle that names this entity in [`crate::World`] calls.
    fn handle(&self) -> EntityHandle;
    /// Whether the entity still exists in the game.
    fn exists(&self) -> bool;
    /// The entity's position in world space.
    fn position(&self) -> Result<crate::Vec3>;
    /// The entity's yaw heading.
    fn heading(&self) -> Result<crate::Heading>;
    /// Moves the entity to `position`.
    fn set_position(&self, position: crate::Vec3) -> Result<()>;
    /// Sets the entity's yaw heading.
    fn set_heading(&self, heading: crate::Heading) -> Result<()>;
    /// Holds the entity where it is, against gravity too, or lets it go.
    fn set_frozen(&self, frozen: bool) -> Result<()>;
    /// Whether the game has the ground around the entity loaded.
    fn is_collision_loaded(&self) -> Result<bool>;
    /// The entity's speed in metres per second.
    fn speed(&self) -> Result<f32>;
    /// The entity's velocity in metres per second.
    fn velocity(&self) -> Result<crate::Vec3>;
    /// The entity's health, as the game counts it.
    fn health(&self) -> Result<f32>;
    /// Sets the entity's health in this game, and in no other (ADR-0030).
    fn set_health(&self, health: f32) -> Result<()>;
    /// Whether the game considers the entity dead.
    fn is_dead(&self) -> Result<bool>;
}

#[cfg(test)]
mod tests {
    use std::mem::size_of;

    use super::EntityHandle;

    #[test]
    fn entity_handle_is_16_bytes() {
        assert_eq!(size_of::<EntityHandle>(), 16);
    }
}
