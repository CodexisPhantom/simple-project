//! Ped and vehicle record codecs (networking.md §5.3–§5.4).
//!
//! A record is a handle, a mask naming the fields present, then those fields.
//! A field is written only when its quantized value differs from the baseline.
//! Without a baseline every field is written, with an absolute position.

use crate::bitbuf::{BitReader, BitWriter};
use crate::error::{Error, Result};
use crate::handle::EntityHandle;
use crate::quant::{AngleCodec, CoordCodec, MovementState, PED_SPEED_BITS, VelocityCodec};
use crate::state::{Occupancy, PedFlags, PedState, SEAT_COUNT, VehicleFlags, VehicleState};

const HANDLE_BITS: u8 = 16;
const MASK_BITS: u8 = 8;
const HEALTH_BITS: u8 = 8;
/// Bits of a record that carries no field.
const EMPTY_RECORD_BITS: u32 = (HANDLE_BITS + MASK_BITS) as u32;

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

/// Steps per m/s of the ped speed field.
const SPEED_SCALE: f32 = 8.0;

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

    fn write(self, codec: CoordCodec, out: &mut BitWriter<'_>) -> Result<()> {
        let (codes, bits) = match self {
            Self::Unchanged => return Ok(()),
            Self::Relative(codes) => (codes, codec.bits),
            Self::Absolute(codes) => (codes, CoordCodec::ABSOLUTE.bits),
        };
        codes
            .into_iter()
            .try_for_each(|code| out.write_signed(code, bits))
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

/// Writes one ped record and returns the state the decoder will hold, or
/// `None`, with nothing written, when the record does not fit.
pub(crate) fn write_ped(
    out: &mut BitWriter<'_>,
    handle: EntityHandle,
    now: &PedState,
    base: Option<&PedState>,
) -> Result<Option<PedState>> {
    let codec = CoordCodec::PED_REL;
    let base_position = base.map(|base| base.position);
    let position = Position::between(codec, now.position, base_position);
    let yaw = AngleCodec::PED_YAW.encode(now.yaw);
    let speed = speed_code(now.speed);

    let changed = |bit: u8, differs: fn(&PedState, &PedState) -> bool| match base {
        Some(base) if !differs(now, base) => 0,
        _ => bit,
    };
    let mask = position.mask()
        | changed(PED_YAW, |now, base| {
            AngleCodec::PED_YAW.encode(now.yaw) != AngleCodec::PED_YAW.encode(base.yaw)
        })
        | changed(PED_MOVEMENT, |now, base| now.movement != base.movement)
        | changed(PED_SPEED, |now, base| {
            speed_code(now.speed) != speed_code(base.speed)
        })
        | changed(PED_HEALTH, |now, base| now.health != base.health)
        | changed(PED_FLAGS, |now, base| now.flags != base.flags);

    let bits = EMPTY_RECORD_BITS
        + position_bits(codec, mask)
        + field_bits(mask, PED_YAW, AngleCodec::PED_YAW.bits)
        + field_bits(mask, PED_MOVEMENT, MovementState::BITS)
        + field_bits(mask, PED_SPEED, PED_SPEED_BITS)
        + field_bits(mask, PED_HEALTH, HEALTH_BITS)
        + field_bits(mask, PED_FLAGS, PedFlags::BITS);
    if bits > out.free_bits() {
        return Ok(None);
    }

    out.write_bits(u32::from(handle.bits()), HANDLE_BITS)?;
    out.write_bits(u32::from(mask), MASK_BITS)?;
    position.write(codec, out)?;
    let mut decoded = *now;
    if let Some(position) = position.resolve(codec, base_position) {
        decoded.position = position;
    }
    if mask & PED_YAW != 0 {
        out.write_bits(yaw, AngleCodec::PED_YAW.bits)?;
        decoded.yaw = AngleCodec::PED_YAW.decode(yaw);
    } else if let Some(base) = base {
        decoded.yaw = base.yaw;
    }
    if mask & PED_MOVEMENT != 0 {
        out.write_bits(u32::from(now.movement.wire()), MovementState::BITS)?;
    }
    if mask & PED_SPEED != 0 {
        out.write_bits(speed, PED_SPEED_BITS)?;
        decoded.speed = speed_value(speed);
    } else if let Some(base) = base {
        decoded.speed = base.speed;
    }
    if mask & PED_HEALTH != 0 {
        out.write_bits(u32::from(now.health), HEALTH_BITS)?;
    }
    if mask & PED_FLAGS != 0 {
        out.write_bits(u32::from(now.flags.wire()), PedFlags::BITS)?;
    }
    Ok(Some(decoded))
}

/// Writes one vehicle record; the result is as for [`write_ped`].
pub(crate) fn write_vehicle(
    out: &mut BitWriter<'_>,
    handle: EntityHandle,
    now: &VehicleState,
    base: Option<&VehicleState>,
) -> Result<Option<VehicleState>> {
    let codec = CoordCodec::VEHICLE_REL;
    let angle = AngleCodec::VEHICLE;
    let speed = VelocityCodec::VEHICLE;
    let base_position = base.map(|base| base.position);
    let position = Position::between(codec, now.position, base_position);
    let rotation = now.rotation.map(|axis| angle.encode(axis));
    let velocity = now.velocity.map(|axis| speed.encode(axis));

    let mut mask = position.mask();
    if base.is_none_or(|base| base.rotation.map(|axis| angle.encode(axis)) != rotation) {
        mask |= VEHICLE_ROTATION;
    }
    if base.is_none_or(|base| base.velocity.map(|axis| speed.encode(axis)) != velocity) {
        mask |= VEHICLE_VELOCITY;
    }
    if base.is_none_or(|base| base.flags != now.flags) {
        mask |= VEHICLE_FLAGS;
    }
    if base.is_none_or(|base| base.occupancy != now.occupancy) {
        mask |= VEHICLE_OCCUPANCY;
    }

    let bits = EMPTY_RECORD_BITS
        + position_bits(codec, mask)
        + field_bits(mask, VEHICLE_ROTATION, 3 * angle.bits)
        + field_bits(mask, VEHICLE_VELOCITY, 3 * speed.bits)
        + field_bits(mask, VEHICLE_FLAGS, VehicleFlags::BITS)
        + field_bits(mask, VEHICLE_OCCUPANCY, occupancy_bits(&now.occupancy));
    if bits > out.free_bits() {
        return Ok(None);
    }

    out.write_bits(u32::from(handle.bits()), HANDLE_BITS)?;
    out.write_bits(u32::from(mask), MASK_BITS)?;
    position.write(codec, out)?;
    let mut decoded = *now;
    if let Some(position) = position.resolve(codec, base_position) {
        decoded.position = position;
    }
    if mask & VEHICLE_ROTATION != 0 {
        for code in rotation {
            out.write_bits(code, angle.bits)?;
        }
        decoded.rotation = rotation.map(|code| angle.decode(code));
    } else if let Some(base) = base {
        decoded.rotation = base.rotation;
    }
    if mask & VEHICLE_VELOCITY != 0 {
        for code in velocity {
            out.write_signed(code, speed.bits)?;
        }
        decoded.velocity = velocity.map(|code| speed.decode(code));
    } else if let Some(base) = base {
        decoded.velocity = base.velocity;
    }
    if mask & VEHICLE_FLAGS != 0 {
        out.write_bits(u32::from(now.flags.wire()), VehicleFlags::BITS)?;
    }
    if mask & VEHICLE_OCCUPANCY != 0 {
        write_occupancy(out, &now.occupancy)?;
    }
    Ok(Some(decoded))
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
        state.speed = speed_value(input.read_bits(PED_SPEED_BITS)?);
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

fn write_occupancy(out: &mut BitWriter<'_>, occupancy: &Occupancy) -> Result<()> {
    let seats = occupancy.seats();
    let taken = seats.iter().enumerate().fold(0, |mask, (seat, occupant)| {
        mask | u32::from(occupant.is_some()) << seat
    });
    out.write_bits(taken, SEAT_COUNT as u8)?;
    seats
        .iter()
        .flatten()
        .try_for_each(|occupant| out.write_bits(u32::from(occupant.bits()), HANDLE_BITS))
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

fn occupancy_bits(occupancy: &Occupancy) -> u8 {
    let taken = occupancy.seats().iter().flatten().count();
    (SEAT_COUNT + taken * usize::from(HANDLE_BITS)) as u8
}

const fn field_bits(mask: u8, field: u8, bits: u8) -> u32 {
    if mask & field != 0 { bits as u32 } else { 0 }
}

const fn position_bits(codec: CoordCodec, mask: u8) -> u32 {
    field_bits(mask, POSITION_RELATIVE, 3 * codec.bits)
        + field_bits(mask, POSITION_ABSOLUTE, 3 * CoordCodec::ABSOLUTE.bits)
}

fn read_signed3(input: &mut BitReader<'_>, bits: u8) -> Result<[i32; 3]> {
    Ok([
        input.read_signed(bits)?,
        input.read_signed(bits)?,
        input.read_signed(bits)?,
    ])
}

fn speed_code(mps: f32) -> u32 {
    ((mps * SPEED_SCALE).round() as u32).min((1 << PED_SPEED_BITS) - 1)
}

fn speed_value(code: u32) -> f32 {
    code as f32 / SPEED_SCALE
}
