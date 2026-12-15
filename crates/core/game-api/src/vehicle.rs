//! Drivable vehicles and their seats.

use crate::entity::{Entity, EntityHandle};
use crate::error::Result;
use crate::ped::Seat;

/// A drivable entity.
pub trait Vehicle: Entity {
    /// The ped in the driver's seat, if any.
    fn driver(&self) -> Result<Option<EntityHandle>>;
    /// The occupant of `seat`, if any.
    fn occupant(&self, seat: Seat) -> Result<Option<EntityHandle>>;
    /// How many seats the vehicle has.
    fn seat_count(&self) -> Result<u8>;
}
