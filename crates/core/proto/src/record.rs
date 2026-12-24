//! Ped and vehicle record codecs (networking.md §5.3–§5.4).
//!
//! A record is a handle, a mask naming the fields present, then those fields.
//! A field is written only when its quantized value differs from the baseline.
//! Without a baseline every field is written, with an absolute position.

use crate::bitbuf::{BitReader, BitWriter, Register};
use crate::codes::{PedCodes, VehicleCodes};
use crate::error::{Error, Result};
use crate::handle::EntityHandle;
use crate::quant::{
    AngleCodec, CoordCodec, MovementState, PED_SPEED_BITS, SpeedCodec, VelocityCodec,
};
use crate::state::{Occupancy, PedFlags, PedState, SEAT_COUNT, VehicleFlags, VehicleState};

const HANDLE_BITS: u8 = 16;
const MASK_BITS: u8 = 8;
const HEALTH_BITS: u8 = 8;

const POSITION_RELATIVE: u8 = 1 << 0;
const POSITION_ABSOLUTE: u8 = 1 << 1;

const PED_YAW: u8 = 1 << 2;
const PED_MOVEMENT: u8 = 1 << 3;
const PED_SPEED: u8 = 1 << 4;
const PED_HEALTH: u8 = 1 << 5;
const PED_FLAGS: u8 = 1 << 6;
const PED_RESERVED: u8 = 1 << 7;

const VEHICLE_ROTATION: u8 = 1 << 2;
const VEHICLE_VELOCITY: u8 = 1 << 3;
const VEHICLE_FLAGS: u8 = 1 << 4;
const VEHICLE_OCCUPANCY: u8 = 1 << 5;
/// Bit 6 is named `damage` in the plan but has no field layout, so a record
/// that sets it cannot be read any more than one that sets bit 7.
const VEHICLE_RESERVED: u8 = 1 << 6 | 1 << 7;

/// What a decoder knows about the entity a handle names: its kind, and the
/// state the sender encoded against, if there is one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Baseline<'a> {
    /// The handle names a ped.
    Ped(Option<&'a PedState>),
    /// The handle names a vehicle.
    Vehicle(Option<&'a VehicleState>),
}

/// One decoded record: the complete state, with unsent fields taken from the
/// baseline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Record {
    /// A ped record.
    Ped(EntityHandle, PedState),
    /// A vehicle record.
    Vehicle(EntityHandle, VehicleState),
}

#[derive(Clone, Copy)]
enum Position {
    Unchanged,
    Relative([i32; 3]),
    Absolute([i32; 3]),
}

impl Position {
    fn between(codec: CoordCodec, now: [f32; 3], base: Option<[f32; 3]>) -> Self {
        match base.and_then(|base| relative_codes(codec, now, base)) {
            Some([0, 0, 0]) => Self::Unchanged,
            Some(codes) => Self::Relative(codes),
            None => Self::Absolute(now.map(|axis| CoordCodec::ABSOLUTE.encode(axis))),
        }
    }

    const fn mask(self) -> u8 {
        match self {
            Self::Unchanged => 0,
            Self::Relative(_) => POSITION_RELATIVE,
            Self::Absolute(_) => POSITION_ABSOLUTE,
        }
    }

    #[inline]
    fn put(self, codec: CoordCodec, record: &mut Register) {
        let (codes, bits) = match self {
            Self::Unchanged => return,
            Self::Relative(codes) => (codes, codec.bits),
            Self::Absolute(codes) => (codes, CoordCodec::ABSOLUTE.bits),
        };
        for code in codes {
            record.push(code as u32, bits);
        }
    }

    fn read(codec: CoordCodec, mask: u8, input: &mut BitReader<'_>) -> Result<Self> {
        Ok(if mask & POSITION_RELATIVE != 0 {
            Self::Relative(read_signed3(input, codec.bits)?)
        } else if mask & POSITION_ABSOLUTE != 0 {
            Self::Absolute(read_signed3(input, CoordCodec::ABSOLUTE.bits)?)
        } else {
            Self::Unchanged
        })
    }

    /// The position both ends hold after this field, or `None` when it needs a
    /// baseline that is not there.
    fn resolve(self, codec: CoordCodec, base: Option<[f32; 3]>) -> Option<[f32; 3]> {
        match self {
            Self::Unchanged => base,
            Self::Relative(codes) => {
                base.map(|base| std::array::from_fn(|i| base[i] + codec.decode(codes[i])))
            }
            Self::Absolute(codes) => Some(codes.map(|code| CoordCodec::ABSOLUTE.decode(code))),
        }
    }
}

/// The offset codes, or `None` when an axis is out of the codec's range.
fn relative_codes(codec: CoordCodec, now: [f32; 3], base: [f32; 3]) -> Option<[i32; 3]> {
    let mut codes = [0; 3];
    for axis in 0..3 {
        let offset = now[axis] - base[axis];
        codes[axis] = codec.encode(offset);
        // `encode` saturates, so an offset out of range is one it cannot
        // reproduce to half a step. A NaN fails the comparison too.
        let error = (codec.decode(codes[axis]) - offset).abs();
        if error.is_nan() || error > codec.step() / 2.0 {
            return None;
        }
    }
    Some(codes)
}

/// Writes one ped record and returns what the decoder will hold, or `None`, with nothing written,
/// when the record does not fit.
pub(crate) fn write_ped(
    out: &mut BitWriter<'_>,
    handle: EntityHandle,
    now: &PedCodes,
    base: Option<&PedCodes>,
) -> Option<PedCodes> {
    let codec = CoordCodec::PED_REL;
    let base_position = base.map(|base| base.position);
    let position = Position::between(codec, now.position, base_position);

    let changed = |bit: u8, differs: fn(&PedCodes, &PedCodes) -> bool| match base {
        Some(base) if !differs(now, base) => 0,
        _ => bit,
    };
    let mask = position.mask()
        | changed(PED_YAW, |now, base| now.yaw != base.yaw)
        | changed(PED_MOVEMENT, |now, base| now.movement != base.movement)
        | changed(PED_SPEED, |now, base| now.speed != base.speed)
        | changed(PED_HEALTH, |now, base| now.health != base.health)
        | changed(PED_FLAGS, |now, base| now.flags != base.flags);

    let mut record = Register::default();
    record.push(u32::from(handle.bits()), HANDLE_BITS);
    record.push(u32::from(mask), MASK_BITS);
    position.put(codec, &mut record);
    if mask & PED_YAW != 0 {
        record.push(u32::from(now.yaw), AngleCodec::PED_YAW.bits);
    }
    if mask & PED_MOVEMENT != 0 {
        record.push(u32::from(now.movement.wire()), MovementState::BITS);
    }
    if mask & PED_SPEED != 0 {
        record.push(u32::from(now.speed), PED_SPEED_BITS);
    }
    if mask & PED_HEALTH != 0 {
        record.push(u32::from(now.health), HEALTH_BITS);
    }
    if mask & PED_FLAGS != 0 {
        record.push(u32::from(now.flags.wire()), PedFlags::BITS);
    }
    if !out.write_register(&record) {
        return None;
    }
    // Every field that was not sent equals the one of the baseline.
    let mut kept = *now;
    if let Some(position) = position.resolve(codec, base_position) {
        kept.position = position;
    }
    Some(kept)
}

/// Writes one vehicle record; the result is as for [`write_ped`].
pub(crate) fn write_vehicle(
    out: &mut BitWriter<'_>,
    handle: EntityHandle,
    now: &VehicleCodes,
    base: Option<&VehicleCodes>,
) -> Option<VehicleCodes> {
    let codec = CoordCodec::VEHICLE_REL;
    let base_position = base.map(|base| base.position);
    let position = Position::between(codec, now.position, base_position);

    let mut mask = position.mask();
    if base.is_none_or(|base| base.rotation != now.rotation) {
        mask |= VEHICLE_ROTATION;
    }
    if base.is_none_or(|base| base.velocity != now.velocity) {
        mask |= VEHICLE_VELOCITY;
    }
    if base.is_none_or(|base| base.flags != now.flags) {
        mask |= VEHICLE_FLAGS;
    }
    if base.is_none_or(|base| !now.seats_as(base)) {
        mask |= VEHICLE_OCCUPANCY;
    }

    let mut record = Register::default();
    record.push(u32::from(handle.bits()), HANDLE_BITS);
    record.push(u32::from(mask), MASK_BITS);
    position.put(codec, &mut record);
    if mask & VEHICLE_ROTATION != 0 {
        for code in now.rotation {
            record.push(u32::from(code), AngleCodec::VEHICLE.bits);
        }
    }
    if mask & VEHICLE_VELOCITY != 0 {
        for code in now.velocity {
            record.push(i32::from(code) as u32, VelocityCodec::VEHICLE.bits);
        }
    }
    if mask & VEHICLE_FLAGS != 0 {
        record.push(u32::from(now.flags.wire()), VehicleFlags::BITS);
    }
    if mask & VEHICLE_OCCUPANCY != 0 {
        record.push(u32::from(now.taken()), SEAT_COUNT as u8);
        for occupant in now.occupants() {
            record.push(u32::from(occupant.bits()), HANDLE_BITS);
        }
    }
    if !out.write_register(&record) {
        return None;
    }
    let mut kept = *now;
    if let Some(position) = position.resolve(codec, base_position) {
        kept.position = position;
    }
    Some(kept)
}

/// Reads one record. `baseline` says what the handle names; an unknown handle
/// ends the datagram, because the record's length depends on its kind.
pub(crate) fn read_record<'b>(
    input: &mut BitReader<'_>,
    baseline: impl FnOnce(EntityHandle) -> Option<Baseline<'b>>,
) -> Result<Record> {
    let handle = EntityHandle::from_bits(input.read_bits(HANDLE_BITS)? as u16);
    let mask = input.read_bits(MASK_BITS)? as u8;
    match baseline(handle).ok_or(Error::UnknownHandle { handle })? {
        Baseline::Ped(base) => {
            read_ped(input, handle, mask, base).map(|state| Record::Ped(handle, state))
        }
        Baseline::Vehicle(base) => {
            read_vehicle(input, handle, mask, base).map(|state| Record::Vehicle(handle, state))
        }
    }
}

fn read_ped(
    input: &mut BitReader<'_>,
    handle: EntityHandle,
    mask: u8,
    base: Option<&PedState>,
) -> Result<PedState> {
    check_mask(mask, PED_RESERVED)?;
    let missing = Error::MissingBaseline { handle };
    let codec = CoordCodec::PED_REL;
    let position = Position::read(codec, mask, input)?;
    let mut state = match base {
        Some(base) => *base,
        // Every field is overwritten below: without a baseline all are required.
        None if mask == full_mask(PED_RESERVED) => PedState {
            position: [0.0; 3],
            yaw: 0.0,
            movement: MovementState::Idle,
            speed: 0.0,
            health: 0,
            flags: PedFlags::NONE,
        },
        None => return Err(missing),
    };
    state.position = position
        .resolve(codec, base.map(|base| base.position))
        .ok_or(missing)?;
    if mask & PED_YAW != 0 {
        state.yaw = AngleCodec::PED_YAW.decode(input.read_bits(AngleCodec::PED_YAW.bits)?);
    }
    if mask & PED_MOVEMENT != 0 {
        let raw = input.read_bits(MovementState::BITS)? as u8;
        state.movement = MovementState::from_wire(raw).ok_or(Error::InvalidMovement { raw })?;
    }
    if mask & PED_SPEED != 0 {
        state.speed = SpeedCodec::decode(input.read_bits(PED_SPEED_BITS)? as u8);
    }
    if mask & PED_HEALTH != 0 {
        state.health = input.read_bits(HEALTH_BITS)? as u8;
    }
    if mask & PED_FLAGS != 0 {
        state.flags = PedFlags::from_wire(input.read_bits(PedFlags::BITS)? as u8);
    }
    Ok(state)
}

fn read_vehicle(
    input: &mut BitReader<'_>,
    handle: EntityHandle,
    mask: u8,
    base: Option<&VehicleState>,
) -> Result<VehicleState> {
    check_mask(mask, VEHICLE_RESERVED)?;
    let missing = Error::MissingBaseline { handle };
    let codec = CoordCodec::VEHICLE_REL;
    let position = Position::read(codec, mask, input)?;
    let mut state = match base {
        Some(base) => *base,
        None if mask == full_mask(VEHICLE_RESERVED) => VehicleState {
            position: [0.0; 3],
            rotation: [0.0; 3],
            velocity: [0.0; 3],
            flags: VehicleFlags::NONE,
            occupancy: Occupancy::EMPTY,
        },
        None => return Err(missing),
    };
    state.position = position
        .resolve(codec, base.map(|base| base.position))
        .ok_or(missing)?;
    if mask & VEHICLE_ROTATION != 0 {
        for axis in &mut state.rotation {
            *axis = AngleCodec::VEHICLE.decode(input.read_bits(AngleCodec::VEHICLE.bits)?);
        }
    }
    if mask & VEHICLE_VELOCITY != 0 {
        state.velocity = read_signed3(input, VelocityCodec::VEHICLE.bits)?
            .map(|code| VelocityCodec::VEHICLE.decode(code));
    }
    if mask & VEHICLE_FLAGS != 0 {
        state.flags = VehicleFlags::from_wire(input.read_bits(VehicleFlags::BITS)? as u8);
    }
    if mask & VEHICLE_OCCUPANCY != 0 {
        state.occupancy = read_occupancy(input)?;
    }
    Ok(state)
}

fn read_occupancy(input: &mut BitReader<'_>) -> Result<Occupancy> {
    let taken = input.read_bits(SEAT_COUNT as u8)?;
    let mut seats = [None; SEAT_COUNT];
    for (seat, occupant) in seats.iter_mut().enumerate() {
        if taken & (1 << seat) != 0 {
            let bits = input.read_bits(HANDLE_BITS)? as u16;
            *occupant = Some(EntityHandle::from_bits(bits));
        }
    }
    Ok(Occupancy::from_seats(seats))
}

/// Refuses a mask this build cannot size: a reserved bit, or both position
/// forms at once.
fn check_mask(mask: u8, reserved: u8) -> Result<()> {
    let both = POSITION_RELATIVE | POSITION_ABSOLUTE;
    if mask & reserved != 0 || mask & both == both {
        return Err(Error::InvalidRecordMask { mask });
    }
    Ok(())
}

/// The mask of a record that needs no baseline: an absolute position and every
/// other field.
const fn full_mask(reserved: u8) -> u8 {
    !(reserved | POSITION_RELATIVE)
}

fn read_signed3(input: &mut BitReader<'_>, bits: u8) -> Result<[i32; 3]> {
    Ok([
        input.read_signed(bits)?,
        input.read_signed(bits)?,
        input.read_signed(bits)?,
    ])
}
