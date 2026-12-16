//! The `Vehicle` trait.

use crate::{Entity, EntityHandle, Result, Seat};

/// A drivable entity.
pub trait Vehicle: Entity {
    /// The ped in the driver seat, if any.
    fn driver(&self) -> Result<Option<EntityHandle>>;
    /// The ped in `seat`, if any.
    fn occupant(&self, seat: Seat) -> Result<Option<EntityHandle>>;
    /// How many seats the vehicle has.
    fn seat_count(&self) -> Result<u8>;
}
