//! Quantization codecs for positions, angles, velocities and the movement enum
//! (networking.md §5.1, §5.3–§5.5).
//!
//! The bit widths and ranges are a wire contract, not tuning knobs: a change alters every
//! record and needs a protocol bump. Signed coordinate and velocity codecs use two's
//! complement over a symmetric range, with step `range / 2^(bits - 1)`. Angles cover the
//! full `2π` circle and wrap modulo one turn, so `0` and `2π-` are adjacent on the wire.
//! No method allocates.

use std::f32::consts::TAU;

/// Bits in the ped speed field (networking.md §5.3: 0–8 m/s at 0.125 m/s per step).
pub const PED_SPEED_BITS: u8 = 6;

/// Signed coordinate codec: a fixed number of bits and a symmetric range in metres.
///
/// The 12-bit ped relative offset is `±16 m` at a 7.8125 mm step, the 14-bit vehicle
/// relative offset is `±256 m` at a 31.25 mm step, and the 23-bit absolute position is
/// `±41 943.04 m` at a 1 cm step (networking.md §5.3–§5.4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CoordCodec {
    /// Width of one quantized axis in bits, `1..=32`.
    pub bits: u8,
    /// Symmetric full-scale range in metres; the positive end is one step short because
    /// the signed code space is two's complement.
    pub range: f32,
}

impl CoordCodec {
    /// Ped position relative to the baseline: 12 bits, ±16 m, 7.8125 mm step.
    pub const PED_REL: Self = Self {
        bits: 12,
        range: 16.0,
    };

    /// Vehicle position relative to the baseline: 14 bits, ±256 m, 31.25 mm step.
    pub const VEHICLE_REL: Self = Self {
        bits: 14,
        range: 256.0,
    };

    /// Ped and vehicle absolute position: 23 bits, 1 cm step over ±41 943 m.
    pub const ABSOLUTE: Self = Self {
        bits: 23,
        range: 41_943.04,
    };

    /// Size of one quantization step in metres (`range / 2^(bits - 1)`).
    #[inline]
    pub const fn step(&self) -> f32 {
        let bits = signed_bits(self.bits);
        self.range / ((1u64 << (bits - 1)) as f32)
    }

    /// Quantizes `metres` to the nearest signed code, saturating at the code range.
    #[inline]
    pub fn encode(&self, metres: f32) -> i32 {
        encode_signed(metres, self.bits, self.range)
    }

    /// Dequantizes a signed code back to metres.
    #[inline]
    pub fn decode(&self, quantized: i32) -> f32 {
        decode_signed(quantized, self.bits, self.range)
    }
}

/// Angle codec over the full `2π` circle, wrapping modulo one turn.
///
/// A 12-bit code is the ped yaw (`2π / 4096`); a 10-bit code is one vehicle rotation axis
/// (`2π / 1024`). Encoding any finite angle wraps it into `0..2π`, so values just below
/// `2π` round to the code adjacent to `0` (networking.md §5.3–§5.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AngleCodec {
    /// Width of the angle in bits, `1..=32`.
    pub bits: u8,
}

impl AngleCodec {
    /// Ped yaw: 12 bits over `2π`, 1.53 mrad (0.088°) per step.
    pub const PED_YAW: Self = Self { bits: 12 };

    /// One vehicle rotation axis (yaw, pitch, roll): 10 bits over `2π`, 6.14 mrad
    /// (0.352°) per step.
    pub const VEHICLE: Self = Self { bits: 10 };

    /// Size of one quantization step in radians (`2π / 2^bits`).
    #[inline]
    pub fn step(&self) -> f32 {
        let bits = u32::from(self.bits.min(32));
        TAU / (1u64 << bits) as f32
    }

    /// Quantizes `radians` to a code modulo one full turn.
    #[inline]
    pub fn encode(&self, radians: f32) -> u32 {
        let bits = u32::from(self.bits.min(32));
        let steps = 1u64 << bits;
        let inv_step = steps as f64 / std::f64::consts::TAU;
        let scaled = f64::from(radians) * inv_step;
        let rounded = (scaled + 0.5_f64.copysign(scaled)) as i64;
        (rounded as u64 & (steps - 1)) as u32
    }

    /// Dequantizes a code to radians in `0..2π`, wrapping codes above `2^bits - 1`.
    #[inline]
    pub fn decode(&self, quantized: u32) -> f32 {
        let bits = u32::from(self.bits.min(32));
        let steps = 1u64 << bits;
        let code = u64::from(quantized) & (steps - 1);
        code as f32 * self.step()
    }
}

/// Velocity codec: signed, symmetric around zero in metres per second.
///
/// The vehicle velocity axis is 10 bits over `±128 m/s` at a 0.25 m/s step
/// (networking.md §5.4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VelocityCodec {
    /// Width of one quantized axis in bits, `1..=32`.
    pub bits: u8,
    /// Symmetric full-scale range in metres per second.
    pub range: f32,
}

impl VelocityCodec {
    /// Vehicle velocity axis: 10 bits, ±128 m/s, 0.25 m/s step.
    pub const VEHICLE: Self = Self {
        bits: 10,
        range: 128.0,
    };

    /// Size of one quantization step in metres per second.
    #[inline]
    pub const fn step(&self) -> f32 {
        let bits = signed_bits(self.bits);
        self.range / ((1u64 << (bits - 1)) as f32)
    }

    /// Quantizes `mps` to the nearest signed code, saturating at the code range.
    #[inline]
    pub fn encode(&self, mps: f32) -> i32 {
        encode_signed(mps, self.bits, self.range)
    }

    /// Dequantizes a signed code back to metres per second.
    #[inline]
    pub fn decode(&self, q: i32) -> f32 {
        decode_signed(q, self.bits, self.range)
    }
}

/// Ped speed codec: 6 bits over 0–8 m/s at a 0.125 m/s step (networking.md §5.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpeedCodec;

impl SpeedCodec {
    const STEPS_PER_MPS: f32 = 8.0;

    /// Quantizes `mps` to the nearest code, saturating at both ends of the range.
    #[inline]
    pub fn encode(mps: f32) -> u8 {
        ((mps * Self::STEPS_PER_MPS).round() as u8).min((1 << PED_SPEED_BITS) - 1)
    }

    /// Dequantizes a code back to metres per second.
    #[inline]
    pub fn decode(code: u8) -> f32 {
        f32::from(code) / Self::STEPS_PER_MPS
    }
}

/// The 5-bit ped movement state of networking.md §5.3.
///
/// Codes `0..=11` are the named states; codes `12..=31` are free for future states and are
/// rejected by [`MovementState::from_wire`] rather than mapped to an existing state.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MovementState {
    /// Standing still.
    Idle = 0,
    /// Walking.
    Walk = 1,
    /// Running.
    Run = 2,
    /// Sprinting.
    Sprint = 3,
    /// Airborne after a jump.
    Jump = 4,
    /// Falling.
    Fall = 5,
    /// Landing.
    Land = 6,
    /// Climbing.
    Climb = 7,
    /// Swimming.
    Swim = 8,
    /// Entering a vehicle.
    EnterVehicle = 9,
    /// Seated in a vehicle.
    InVehicle = 10,
    /// Dead.
    Dead = 11,
}

impl MovementState {
    /// Wire width of the movement field in bits.
    pub const BITS: u8 = 5;

    /// All named states in wire order.
    pub const ALL: [Self; 12] = [
        Self::Idle,
        Self::Walk,
        Self::Run,
        Self::Sprint,
        Self::Jump,
        Self::Fall,
        Self::Land,
        Self::Climb,
        Self::Swim,
        Self::EnterVehicle,
        Self::InVehicle,
        Self::Dead,
    ];

    /// The 5-bit wire value of this state.
    pub const fn wire(self) -> u8 {
        self as u8
    }

    /// Maps a 5-bit wire value to a named state, returning `None` for the 20 free codes.
    pub const fn from_wire(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::Idle),
            1 => Some(Self::Walk),
            2 => Some(Self::Run),
            3 => Some(Self::Sprint),
            4 => Some(Self::Jump),
            5 => Some(Self::Fall),
            6 => Some(Self::Land),
            7 => Some(Self::Climb),
            8 => Some(Self::Swim),
            9 => Some(Self::EnterVehicle),
            10 => Some(Self::InVehicle),
            11 => Some(Self::Dead),
            _ => None,
        }
    }
}

impl From<MovementState> for u8 {
    fn from(state: MovementState) -> Self {
        state.wire()
    }
}

impl TryFrom<u8> for MovementState {
    type Error = u8;

    fn try_from(raw: u8) -> Result<Self, Self::Error> {
        Self::from_wire(raw).ok_or(raw)
    }
}

const fn signed_bits(bits: u8) -> u8 {
    if bits == 0 {
        1
    } else if bits > 32 {
        32
    } else {
        bits
    }
}

fn encode_signed(value: f32, bits: u8, range: f32) -> i32 {
    let bits = signed_bits(bits);
    let half = 1u64 << (bits - 1);
    let min = -(half as i64);
    let max = half as i64 - 1;
    if bits <= 16 {
        let inv_step = half as f32 / range;
        let scaled = value * inv_step;
        (scaled.round() as i32).clamp(min as i32, max as i32)
    } else {
        let inv_step = (half as f64) / f64::from(range);
        let scaled = f64::from(value) * inv_step;
        let rounded = (scaled + 0.5_f64.copysign(scaled)) as i64;
        rounded.clamp(min, max) as i32
    }
}

fn decode_signed(quantized: i32, bits: u8, range: f32) -> f32 {
    let bits = signed_bits(bits);
    let scale = f32::from_bits((127u32 - u32::from(bits - 1)) << 23);
    quantized as f32 * (range * scale)
}

#[cfg(test)]
mod tests {
    use super::{AngleCodec, CoordCodec, MovementState, PED_SPEED_BITS, VelocityCodec};

    use std::f32::consts::{PI, TAU};

    struct SplitMix64(u64);

    impl SplitMix64 {
        fn new(seed: u64) -> Self {
            Self(seed)
        }

        fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut value = self.0;
            value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            value ^ (value >> 31)
        }

        fn unit_f32(&mut self) -> f32 {
            let raw = (self.next_u64() >> 40) as u32;
            raw as f32 / (1u32 << 24) as f32
        }
    }

    fn angular_distance(a: f32, b: f32) -> f32 {
        let mut diff = (a - b).rem_euclid(TAU);
        if diff > PI {
            diff = TAU - diff;
        }
        diff
    }

    #[test]
    fn quant_bit_counts_match_networking_plan() {
        assert_eq!(CoordCodec::PED_REL.bits, 12);
        assert_eq!(CoordCodec::VEHICLE_REL.bits, 14);
        assert_eq!(CoordCodec::ABSOLUTE.bits, 23);
        assert_eq!(AngleCodec::PED_YAW.bits, 12);
        assert_eq!(AngleCodec::VEHICLE.bits, 10);
        assert_eq!(VelocityCodec::VEHICLE.bits, 10);
        assert_eq!(MovementState::BITS, 5);
        assert_eq!(PED_SPEED_BITS, 6);

        assert_eq!(CoordCodec::PED_REL.step(), 0.0078125);
        assert_eq!(CoordCodec::VEHICLE_REL.step(), 0.03125);
        assert_eq!(CoordCodec::ABSOLUTE.step(), 0.01);
        assert_eq!(VelocityCodec::VEHICLE.step(), 0.25);
        assert_eq!(AngleCodec::PED_YAW.step(), TAU / 4096.0);
        assert_eq!(AngleCodec::VEHICLE.step(), TAU / 1024.0);
    }

    #[test]
    fn property_coord_roundtrip_is_within_half_a_step() {
        let mut rng = SplitMix64::new(0x5EED_0051_0000_0001);
        for codec in [
            CoordCodec::PED_REL,
            CoordCodec::VEHICLE_REL,
            CoordCodec::ABSOLUTE,
        ] {
            let step = codec.step();
            let upper = codec.range - step;
            let samples = [-codec.range, -upper, -step, -0.0, 0.0, step, upper];
            for &value in &samples {
                let decoded = codec.decode(codec.encode(value));
                let slack = if codec.bits > 16 {
                    0.5 * f32::EPSILON * decoded.abs()
                } else {
                    0.0
                };
                assert!(
                    (decoded - value).abs() <= step / 2.0 + slack,
                    "{codec:?}: {value} -> {decoded}, step {step}"
                );
            }
            for _ in 0..20_000 {
                let value = -codec.range + 2.0 * codec.range * rng.unit_f32();
                let value = value.min(upper);
                let decoded = codec.decode(codec.encode(value));
                let slack = if codec.bits > 16 {
                    0.5 * f32::EPSILON * decoded.abs()
                } else {
                    0.0
                };
                assert!(
                    (decoded - value).abs() <= step / 2.0 + slack,
                    "{codec:?}: {value} -> {decoded}, step {step}"
                );
            }

            let min = -(1i64 << (codec.bits - 1)) as i32;
            let max = ((1i64 << (codec.bits - 1)) - 1) as i32;
            assert_eq!(codec.encode(codec.range * 2.0), max);
            assert_eq!(codec.encode(-codec.range * 2.0), min);
            assert_eq!(codec.encode(f32::NAN), 0);
            assert_eq!(codec.encode(f32::INFINITY), max);
            assert_eq!(codec.encode(f32::NEG_INFINITY), min);
        }
    }

    #[test]
    fn property_velocity_roundtrip_is_within_half_a_step() {
        let codec = VelocityCodec::VEHICLE;
        let step = codec.step();
        let mut rng = SplitMix64::new(0x5EED_0051_0000_0002);
        for value in [-codec.range, -step, 0.0, step, codec.range - step] {
            let decoded = codec.decode(codec.encode(value));
            assert!(
                (decoded - value).abs() <= step / 2.0,
                "{value} -> {decoded}"
            );
        }
        for _ in 0..20_000 {
            let value = -codec.range + 2.0 * codec.range * rng.unit_f32();
            let value = value.min(codec.range - step);
            let decoded = codec.decode(codec.encode(value));
            assert!(
                (decoded - value).abs() <= step / 2.0,
                "{value} -> {decoded}"
            );
        }
        assert_eq!(codec.encode(1000.0), 511);
        assert_eq!(codec.encode(-1000.0), -512);
    }

    #[test]
    fn coord_encode_rounds_down_just_below_half_a_step() {
        let value = 0.003_906_249_8_f32;
        let step = CoordCodec::PED_REL.step();
        let encoded = CoordCodec::PED_REL.encode(value);
        assert_eq!(encoded, 0);
        let decoded = CoordCodec::PED_REL.decode(encoded);
        assert!((decoded - value).abs() <= step / 2.0);
    }

    #[test]
    fn property_angle_roundtrip_wraps_within_half_a_step() {
        let mut rng = SplitMix64::new(0x5EED_0051_0000_0003);
        for codec in [AngleCodec::PED_YAW, AngleCodec::VEHICLE] {
            let step = codec.step();
            let wraps = [
                0.0,
                -0.0,
                TAU,
                -TAU,
                TAU - 0.0001,
                TAU - step,
                -0.0001,
                PI,
                -PI,
            ];
            for &value in &wraps {
                let decoded = codec.decode(codec.encode(value));
                let bound = step / 2.0 + 0.5 * f32::EPSILON * decoded.abs() + 1e-6;
                let error = angular_distance(decoded, value.rem_euclid(TAU));
                assert!(
                    error <= bound,
                    "{codec:?}: {value} -> {decoded}, wrapped error {error}, step {step}"
                );
            }
            for _ in 0..20_000 {
                let value = (rng.unit_f32() * 4.0 - 2.0) * TAU;
                let decoded = codec.decode(codec.encode(value));
                let bound = step / 2.0 + 0.5 * f32::EPSILON * decoded.abs() + 1e-6;
                let error = angular_distance(decoded, value.rem_euclid(TAU));
                assert!(
                    error <= bound,
                    "{codec:?}: {value} -> {decoded}, wrapped error {error}, step {step}"
                );
            }
            assert_eq!(codec.encode(0.0), 0);
            assert_eq!(codec.encode(TAU), 0);
            assert_eq!(codec.decode(codec.encode(TAU - 0.0001)), 0.0);
            let steps = 1u32 << codec.bits;
            assert_eq!(codec.decode(steps), codec.decode(0));
        }
    }

    #[test]
    fn movement_state_codes_match_the_wire_table() {
        let expected = [
            "idle",
            "walk",
            "run",
            "sprint",
            "jump",
            "fall",
            "land",
            "climb",
            "swim",
            "enter_vehicle",
            "in_vehicle",
            "dead",
        ];
        assert_eq!(MovementState::ALL.len(), expected.len());
        for (index, state) in MovementState::ALL.into_iter().enumerate() {
            assert_eq!(state.wire(), index as u8, "{state:?}");
            assert_eq!(MovementState::from_wire(index as u8), Some(state));
            assert_eq!(u8::from(state), index as u8);
            let debug = format!("{state:?}");
            let snake = debug
                .chars()
                .flat_map(|character| {
                    if character.is_ascii_uppercase() {
                        vec!['_', character.to_ascii_lowercase()]
                    } else {
                        vec![character]
                    }
                })
                .collect::<String>();
            // Strip the leading underscore produced by PascalCase.
            let snake = snake.trim_start_matches('_');
            assert_eq!(snake, expected[index]);
        }
        for raw in 12..=31u8 {
            assert_eq!(MovementState::from_wire(raw), None, "free code {raw}");
        }
        assert_eq!(MovementState::from_wire(32), None);
    }
}
