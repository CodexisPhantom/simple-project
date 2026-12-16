//! The `Ped` trait and the movement, animation and seat values it exchanges.

use crate::{Entity, EntityHandle, Result};

/// A character's desired movement blend ratio: 0.0 idle, 1.0 full sprint.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub struct MovementState(pub f32);

/// Whether an animation is playing and its current playback time.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AnimationState {
    /// Whether the animation is currently playing.
    pub playing: bool,
    /// The current playback time of the animation.
    pub current_time: f32,
}

/// A seat in a vehicle.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Seat {
    /// The driver seat, which the game's natives spell as `-1`.
    Driver,
    /// The front passenger seat.
    FrontRight,
    /// The rear left seat.
    RearLeft,
    /// The rear right seat.
    RearRight,
}

/// A character.
pub trait Ped: Entity {
    /// Whether the ped is inside a vehicle.
    fn is_in_vehicle(&self) -> Result<bool>;
    /// The vehicle the ped is in, if any.
    fn vehicle(&self) -> Result<Option<EntityHandle>>;
    /// The seat the ped occupies, if it is in a vehicle.
    fn seat(&self) -> Result<Option<Seat>>;
    /// The ped's movement blend state.
    fn movement(&self) -> Result<MovementState>;
    /// The ped's current animation state.
    fn animation(&self) -> Result<AnimationState>;
    /// Places the ped in a seat of a vehicle.
    fn put_in_vehicle(&self, vehicle: EntityHandle, seat: Seat) -> Result<()>;
}
