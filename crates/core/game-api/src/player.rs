//! The local player and the 64-byte state snapshot.
//!
//! `PlayerState` is fixed at 64 bytes because `sixm-sync` sizes its snapshot
//! from it (game-adapter.md §3, §12). The crate asserts the size and offsets
//! at compile time so a field edit cannot silently change the layout.

use crate::entity::EntityHandle;
use crate::error::Result;
use crate::geometry::{Heading, Vec3};
use crate::ped::{AnimationState, MovementState, Seat};

/// The local player's state for sync, fixed at 64 bytes.
///
/// Byte layout (game-adapter.md §3):
/// - `position` and `heading`: 0..16
/// - `velocity` and `movement`: 16..32
/// - `animation`: 32..40
/// - `vehicle`: 40..56
/// - `seat` and `flags`: 56..64 (`seat` at 56, `flags` at 57, then padding)
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlayerState {
    /// World position.
    pub position: Vec3,
    /// Heading in radians.
    pub heading: Heading,
    /// Velocity in metres per second.
    pub velocity: Vec3,
    /// Movement state.
    pub movement: MovementState,
    /// Animation state.
    pub animation: AnimationState,
    /// The vehicle the player is in, or [`EntityHandle::NONE`].
    pub vehicle: EntityHandle,
    /// The occupied seat, if the player is in a vehicle.
    pub seat: Option<Seat>,
    /// Per-state sync flags; zero when none apply.
    pub flags: u8,
}

const _: () = assert!(core::mem::size_of::<PlayerState>() == 64);
const _: () = assert!(core::mem::offset_of!(PlayerState, position) == 0);
const _: () = assert!(core::mem::offset_of!(PlayerState, heading) == 12);
const _: () = assert!(core::mem::offset_of!(PlayerState, velocity) == 16);
const _: () = assert!(core::mem::offset_of!(PlayerState, movement) == 28);
const _: () = assert!(core::mem::offset_of!(PlayerState, animation) == 32);
const _: () = assert!(core::mem::offset_of!(PlayerState, vehicle) == 40);
const _: () = assert!(core::mem::offset_of!(PlayerState, seat) == 56);
const _: () = assert!(core::mem::offset_of!(PlayerState, flags) == 57);

/// The local player.
pub trait Player: Send + Sync {
    /// The local player's ped handle.
    fn ped(&self) -> Result<EntityHandle>;
    /// The local player's current state.
    fn state(&self) -> Result<PlayerState>;
    /// The vehicle and seat the player is in, if any.
    fn in_vehicle(&self) -> Result<Option<(EntityHandle, Seat)>>;
}
