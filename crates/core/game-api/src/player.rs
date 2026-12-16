//! The `Player` trait and the 64-byte local player state.

use crate::{AnimationState, EntityHandle, Heading, MovementState, Result, Seat, Vec3};

/// The local player.
pub trait Player: Send + Sync {
    /// The handle of the local player's ped.
    fn ped(&self) -> Result<EntityHandle>;
    /// The local player's full state; 64 bytes, sized by `sixm-sync`.
    fn state(&self) -> Result<PlayerState>;
    /// The vehicle and seat the local player occupies, if any.
    fn in_vehicle(&self) -> Result<Option<(EntityHandle, Seat)>>;
}

/// The local player's state, fixed at 64 bytes.
///
/// Layout from `game-adapter.md` §12: 16 bytes position and heading, 16 bytes
/// velocity and movement, 8 bytes animation, 16 bytes vehicle handle, and 8
/// bytes seat and flags. `sixm-sync` sizes its snapshot from this struct, so
/// the size and field offsets are asserted in tests rather than left implicit.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlayerState {
    /// The ped's position, 12 bytes at offset 0.
    pub position: Vec3,
    /// The ped's yaw heading, 4 bytes at offset 12.
    pub heading: Heading,
    /// The derived velocity vector, 12 bytes at offset 16.
    pub velocity: Vec3,
    /// The movement blend ratio, 4 bytes at offset 28.
    pub movement: MovementState,
    /// The animation state, 8 bytes at offset 32.
    pub animation: AnimationState,
    /// The vehicle handle, 16 bytes at offset 40; all-zero when on foot.
    pub vehicle: EntityHandle,
    /// The seat occupied, at offset 56; `None` when not in a vehicle.
    pub seat: Option<Seat>,
    /// Opaque state flags, at offset 60.
    pub flags: u32,
}

#[cfg(test)]
mod tests {
    use std::mem::{offset_of, size_of};

    use super::PlayerState;

    #[test]
    fn player_state_is_64_bytes() {
        assert_eq!(size_of::<PlayerState>(), 64);
        assert_eq!(offset_of!(PlayerState, position), 0);
        assert_eq!(offset_of!(PlayerState, velocity), 16);
        assert_eq!(offset_of!(PlayerState, animation), 32);
        assert_eq!(offset_of!(PlayerState, vehicle), 40);
        assert_eq!(offset_of!(PlayerState, seat), 56);
    }
}
