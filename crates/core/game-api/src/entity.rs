//! Entities: handles, kinds and the common entity trait.
//!
//! [`EntityHandle`] is the opaque 16-byte value core crates pass around. Its
//! internal layout is an adapter concern (layering rule 2); all-zero means no
//! entity, which is also what a defaulted `PlayerState` carries.

use crate::error::Result;
use crate::geometry::{Heading, Vec3};

/// An opaque 16-byte handle to a game entity.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct EntityHandle {
    raw: [u64; 2],
}

impl EntityHandle {
    /// The absent handle (all bits zero).
    pub const NONE: Self = Self { raw: [0, 0] };

    /// Builds a handle from its two opaque parts.
    pub const fn from_parts(first: u64, second: u64) -> Self {
        Self {
            raw: [first, second],
        }
    }

    /// Returns the two opaque parts.
    pub const fn parts(self) -> (u64, u64) {
        (self.raw[0], self.raw[1])
    }

    /// Whether this is [`Self::NONE`].
    pub const fn is_none(self) -> bool {
        self.raw[0] == 0 && self.raw[1] == 0
    }
}

const _: () = assert!(core::mem::size_of::<EntityHandle>() == 16);

/// The kind of thing an entity is. v1 has peds and vehicles only
/// (networking.md §7.6).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntityKind {
    /// A character.
    Ped,
    /// A drivable vehicle.
    Vehicle,
}

/// Anything with a position and a handle.
pub trait Entity: Send + Sync {
    /// The entity's handle.
    fn handle(&self) -> EntityHandle;
    /// Whether the entity still exists in the game.
    fn exists(&self) -> bool;
    /// The entity's world position.
    fn position(&self) -> Result<Vec3>;
    /// The entity's heading.
    fn heading(&self) -> Result<Heading>;
    /// Moves the entity to `position`.
    fn set_position(&self, position: Vec3) -> Result<()>;
    /// Sets the entity's heading.
    fn set_heading(&self, heading: Heading) -> Result<()>;
    /// The entity's speed in metres per second.
    fn speed(&self) -> Result<f32>;
    /// Whether the game reports the entity dead.
    fn is_dead(&self) -> Result<bool>;
}
