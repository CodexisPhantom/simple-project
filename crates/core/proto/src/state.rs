//! The plain values the record codecs encode (networking.md §5.3–§5.4).
//!
//! These types know nothing about the game, a snapshot or a client. Lengths
//! are metres, angles radians and speeds metres per second.

use crate::control::Seat;
use crate::handle::EntityHandle;
use crate::quant::MovementState;

/// Seats a vehicle record can name.
pub const SEAT_COUNT: usize = 4;

macro_rules! wire_flags {
    ($(#[$meta:meta])* $name:ident, $bits:literal, { $($(#[$flag_meta:meta])* $flag:ident = $bit:literal,)* }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        pub struct $name(u8);

        impl $name {
            /// Wire width of the field in bits.
            pub const BITS: u8 = $bits;
            /// No flag set.
            pub const NONE: Self = Self(0);
            $($(#[$flag_meta])* pub const $flag: Self = Self(1 << $bit);)*

            /// Both sets of flags together.
            pub const fn with(self, other: Self) -> Self {
                Self(self.0 | other.0)
            }

            /// Whether every flag of `other` is set.
            pub const fn contains(self, other: Self) -> bool {
                self.0 & other.0 == other.0
            }

            /// The wire value.
            pub const fn wire(self) -> u8 {
                self.0
            }

            /// Reads a wire value; bits above [`Self::BITS`] are ignored.
            pub const fn from_wire(raw: u8) -> Self {
                Self(raw & ((1 << Self::BITS) - 1))
            }
        }
    };
}

wire_flags!(
    /// The 4-bit ped flags.
    PedFlags, 4, {
        /// Moving on its own feet.
        ON_FOOT = 0,
        /// Attached to another entity, such as the vehicle it sits in.
        ATTACHED = 1,
        /// Held in place.
        FROZEN = 2,
        /// Dead.
        DEAD = 3,
    }
);

wire_flags!(
    /// The 6-bit vehicle flags.
    VehicleFlags, 6, {
        /// The engine is running.
        ENGINE_ON = 0,
        /// The brakes are applied.
        BRAKING = 1,
        /// The wheels are turning.
        ROLLING = 2,
        /// No wheel touches the ground.
        AIRBORNE = 3,
        /// The siren is on.
        SIREN = 4,
        /// The vehicle is visibly damaged.
        DAMAGED = 5,
    }
);

/// The replicated state of one ped.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PedState {
    /// World position.
    pub position: [f32; 3],
    /// Heading.
    pub yaw: f32,
    /// Movement state.
    pub movement: MovementState,
    /// Speed on foot.
    pub speed: f32,
    /// Cosmetic health: nothing gameplay-facing may read it (ADR-0030).
    pub health: u8,
    /// Flags.
    pub flags: PedFlags,
}

/// The replicated state of one vehicle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VehicleState {
    /// World position.
    pub position: [f32; 3],
    /// Yaw, pitch and roll.
    pub rotation: [f32; 3],
    /// Linear velocity.
    pub velocity: [f32; 3],
    /// Flags.
    pub flags: VehicleFlags,
    /// Who sits where.
    pub occupancy: Occupancy,
}

/// The occupants of a vehicle, one optional handle per seat.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Occupancy {
    seats: [Option<EntityHandle>; SEAT_COUNT],
}

impl Occupancy {
    /// An empty vehicle.
    pub const EMPTY: Self = Self {
        seats: [None; SEAT_COUNT],
    };

    /// This occupancy with `occupant` in `seat`.
    #[must_use]
    pub const fn with(mut self, seat: Seat, occupant: EntityHandle) -> Self {
        self.seats[seat as usize] = Some(occupant);
        self
    }

    /// The occupant of `seat`.
    pub const fn get(&self, seat: Seat) -> Option<EntityHandle> {
        self.seats[seat as usize]
    }

    pub(crate) const fn seats(&self) -> &[Option<EntityHandle>; SEAT_COUNT] {
        &self.seats
    }

    pub(crate) const fn from_seats(seats: [Option<EntityHandle>; SEAT_COUNT]) -> Self {
        Self { seats }
    }
}

#[cfg(test)]
mod tests {
    use super::{Occupancy, PedFlags, VehicleFlags};
    use crate::control::Seat;
    use crate::handle::EntityHandle;

    #[test]
    fn flags_keep_their_documented_bits() {
        let ped = [
            PedFlags::ON_FOOT,
            PedFlags::ATTACHED,
            PedFlags::FROZEN,
            PedFlags::DEAD,
        ];
        assert_eq!(ped.map(PedFlags::wire), [1, 2, 4, 8]);
        let vehicle = [
            VehicleFlags::ENGINE_ON,
            VehicleFlags::BRAKING,
            VehicleFlags::ROLLING,
            VehicleFlags::AIRBORNE,
            VehicleFlags::SIREN,
            VehicleFlags::DAMAGED,
        ];
        assert_eq!(vehicle.map(VehicleFlags::wire), [1, 2, 4, 8, 16, 32]);
        assert_eq!(PedFlags::from_wire(0xff).wire(), 0x0f);
        assert!(!PedFlags::DEAD.contains(PedFlags::DEAD.with(PedFlags::FROZEN)));
    }

    #[test]
    fn occupancy_seats_follow_the_seat_index() {
        let handle = EntityHandle::new(9, 1).unwrap();
        let seats = [
            Seat::Driver,
            Seat::FrontRight,
            Seat::RearLeft,
            Seat::RearRight,
        ];
        for (index, seat) in seats.into_iter().enumerate() {
            let occupancy = Occupancy::EMPTY.with(seat, handle);
            assert_eq!(occupancy.get(seat), Some(handle));
            assert_eq!(occupancy.seats()[index], Some(handle));
        }
    }
}
