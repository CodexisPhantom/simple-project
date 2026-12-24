//! States in the codes of the wire (networking.md §5.3–§5.4): what two of them are compared by,
//! what a record is written from, and what a baseline ring keeps.
//!
//! A server packs a state once and writes it for every client that sees it. That is exact, since a
//! client only ever holds decoded values.

use crate::control::Seat;
use crate::handle::EntityHandle;
use crate::quant::{AngleCodec, MovementState, SpeedCodec, VelocityCodec};
use crate::state::{Occupancy, PedFlags, PedState, SEAT_COUNT, VehicleFlags, VehicleState};

/// A [`PedState`] in 20 bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PedCodes {
    /// In metres: what is sent of it depends on the baseline.
    pub position: [f32; 3],
    /// Code of [`AngleCodec::PED_YAW`].
    pub yaw: u16,
    /// Sent as it is.
    pub movement: MovementState,
    /// Code of [`SpeedCodec`].
    pub speed: u8,
    /// Sent as it is.
    pub health: u8,
    /// Sent as they are.
    pub flags: PedFlags,
}

impl PedCodes {
    /// The codes of `state`.
    #[inline]
    pub fn of(state: &PedState) -> Self {
        Self {
            position: state.position,
            yaw: AngleCodec::PED_YAW.encode(state.yaw) as u16,
            movement: state.movement,
            speed: SpeedCodec::encode(state.speed),
            health: state.health,
            flags: state.flags,
        }
    }

    /// The state they stand for.
    #[inline]
    pub fn state(&self) -> PedState {
        PedState {
            position: self.position,
            yaw: AngleCodec::PED_YAW.decode(u32::from(self.yaw)),
            movement: self.movement,
            speed: SpeedCodec::decode(self.speed),
            health: self.health,
            flags: self.flags,
        }
    }
}

const SEATS: [Seat; SEAT_COUNT] = [
    Seat::Driver,
    Seat::FrontRight,
    Seat::RearLeft,
    Seat::RearRight,
];

/// A [`VehicleState`] in 36 bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VehicleCodes {
    /// In metres: what is sent of it depends on the baseline.
    pub position: [f32; 3],
    /// Codes of [`AngleCodec::VEHICLE`].
    pub rotation: [u16; 3],
    /// Codes of [`VelocityCodec::VEHICLE`].
    pub velocity: [i16; 3],
    /// Sent as they are.
    pub flags: VehicleFlags,
    /// The handles of the seats in `taken`, and 0 in the others.
    pub occupants: [EntityHandle; SEAT_COUNT],
    /// Bit `i` is seat `i`.
    pub taken: u8,
}

impl VehicleCodes {
    /// The codes of `state`.
    #[inline]
    pub fn of(state: &VehicleState) -> Self {
        let codes = Self {
            position: state.position,
            rotation: state
                .rotation
                .map(|angle| AngleCodec::VEHICLE.encode(angle) as u16),
            velocity: state
                .velocity
                .map(|axis| VelocityCodec::VEHICLE.encode(axis) as i16),
            flags: state.flags,
            occupants: [EntityHandle::from_bits(0); SEAT_COUNT],
            taken: 0,
        };
        codes.with_occupancy(&state.occupancy)
    }

    /// The same with these in the seats. Who sits in a vehicle has a name of its own for every
    /// client, the rest of the codes does not.
    #[inline]
    #[must_use]
    pub fn with_occupancy(mut self, occupancy: &Occupancy) -> Self {
        self.taken = 0;
        self.occupants = [EntityHandle::from_bits(0); SEAT_COUNT];
        for (seat, occupant) in occupancy.seats().iter().enumerate() {
            if let Some(occupant) = *occupant {
                self.taken |= 1 << seat;
                self.occupants[seat] = occupant;
            }
        }
        self
    }

    /// Whether the same sit in the same seats.
    pub(crate) fn seats_as(&self, other: &Self) -> bool {
        self.taken == other.taken && self.occupants == other.occupants
    }

    /// Bit `i` is whether seat `i` is taken.
    pub(crate) fn taken(&self) -> u8 {
        self.taken
    }

    /// The handles in the taken seats, in the order of the seats.
    pub(crate) fn occupants(&self) -> impl Iterator<Item = EntityHandle> + '_ {
        (0..SEAT_COUNT)
            .filter(|seat| self.taken & (1 << seat) != 0)
            .map(|seat| self.occupants[seat])
    }

    /// The state they stand for.
    #[inline]
    pub fn state(&self) -> VehicleState {
        let occupancy = SEATS
            .into_iter()
            .zip(self.occupants)
            .filter(|(seat, _)| self.taken & (1 << *seat as u8) != 0)
            .fold(Occupancy::EMPTY, |occupancy, (seat, occupant)| {
                occupancy.with(seat, occupant)
            });
        VehicleState {
            position: self.position,
            rotation: self
                .rotation
                .map(|code| AngleCodec::VEHICLE.decode(u32::from(code))),
            velocity: self
                .velocity
                .map(|code| VelocityCodec::VEHICLE.decode(i32::from(code))),
            flags: self.flags,
            occupancy,
        }
    }
}
