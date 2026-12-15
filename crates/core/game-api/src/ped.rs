//! Peds, seats, movement and animation.

use crate::entity::{Entity, EntityHandle};
use crate::error::Result;

/// Where a ped sits in a vehicle: the closed set of networking.md §7.2.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Seat {
    /// The driver's seat.
    Driver,
    /// Front passenger seat.
    FrontRight,
    /// Rear left seat.
    RearLeft,
    /// Rear right seat.
    RearRight,
}

/// How a ped is moving; mirrors the wire movement enum of networking.md §5.3.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MovementState {
    /// Standing still.
    #[default]
    Idle,
    /// Walking.
    Walk,
    /// Running.
    Run,
    /// Sprinting.
    Sprint,
    /// Jumping.
    Jump,
    /// Falling.
    Fall,
    /// Landing.
    Land,
    /// Climbing.
    Climb,
    /// Swimming.
    Swim,
    /// Entering a vehicle.
    EnterVehicle,
    /// Inside a vehicle.
    InVehicle,
    /// Dead.
    Dead,
}

/// One animation in progress; 8 bytes inside `PlayerState`
/// (game-adapter.md §3).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AnimationState {
    /// Whether an animation is playing.
    pub playing: bool,
    /// Current time within the animation, in seconds.
    pub current_time: f32,
}

const _: () = assert!(core::mem::size_of::<AnimationState>() == 8);

/// A character.
pub trait Ped: Entity {
    /// Whether the ped is in any vehicle.
    fn is_in_vehicle(&self) -> Result<bool>;
    /// The vehicle the ped is in, if any.
    fn vehicle(&self) -> Result<Option<EntityHandle>>;
    /// The seat the ped occupies, if any.
    fn seat(&self) -> Result<Option<Seat>>;
    /// The ped's movement state.
    fn movement(&self) -> Result<MovementState>;
    /// The ped's animation state.
    fn animation(&self) -> Result<AnimationState>;
    /// Places the ped in `seat` of `vehicle`.
    fn put_in_vehicle(&self, vehicle: EntityHandle, seat: Seat) -> Result<()>;
}
