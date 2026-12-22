//! Byte layouts of the position log (observability.md §6.2).
//!
//! A 128-byte header followed by fixed 32-byte little-endian records. Every
//! encoder returns a stack array and every decoder takes a byte slice, so a
//! malformed or truncated file never panics.

use std::f32::consts::TAU;

use crate::error::{Error, Result};

use super::{
    BuildId, ClockSample, EventKind, EventSample, PeerId, PositionLogHeader, Record, Sample,
    SampleFlags, SampleRole, SessionId,
};

/// Magic at byte offset 0 of the header.
pub const MAGIC: [u8; 8] = *b"SIXMPLOG";

/// Format version stored at byte offset 8 of the header.
pub const FORMAT_VERSION: u16 = 1;

/// Size of the position log header in bytes.
pub const HEADER_SIZE: usize = 128;

/// Size of every position log record in bytes.
pub const RECORD_SIZE: usize = 32;

/// Sample period stored at offset 50 of the header, in ticks (one per tick).
pub const SAMPLE_PERIOD_TICKS: u16 = 1;

/// Record kind byte of a `SAMPLE` record.
pub const SAMPLE_KIND: u8 = 1;

/// Record kind byte of an `EVENT` record.
pub const EVENT_KIND: u8 = 2;

/// Record kind byte of a `CLOCK` record.
pub const CLOCK_KIND: u8 = 3;

/// The encoded header as a fixed-size array.
pub type HeaderBytes = [u8; HEADER_SIZE];

/// One encoded record as a fixed-size array.
pub type RecordBytes = [u8; RECORD_SIZE];

/// Conversion between radians and the 16-bit heading unit.
const HEADING_SCALE: f32 = 65536.0 / TAU;

/// Encodes a header into its exact 128-byte little-endian layout.
pub fn encode_header(header: &PositionLogHeader) -> HeaderBytes {
    let mut bytes = [0u8; HEADER_SIZE];
    bytes[0..8].copy_from_slice(&MAGIC);
    bytes[8..10].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
    bytes[10] = header.role.to_byte();
    bytes[12..16].copy_from_slice(&header.protocol_version.to_le_bytes());
    bytes[16..20].copy_from_slice(&header.tick_rate_hz.to_le_bytes());

    let (pe_timestamp, image_hash) = match header.game_build {
        Some(build) => (build.pe_timestamp, build.image_hash),
        None => (0, [0u8; 12]),
    };
    bytes[20..24].copy_from_slice(&pe_timestamp.to_le_bytes());
    bytes[24..36].copy_from_slice(&image_hash);

    bytes[36..40].copy_from_slice(&header.first_tick.to_le_bytes());
    bytes[40..48].copy_from_slice(&header.session.0.to_le_bytes());
    bytes[48..50].copy_from_slice(&header.peer.0.to_le_bytes());
    bytes[50..52].copy_from_slice(&SAMPLE_PERIOD_TICKS.to_le_bytes());
    bytes[52..60].copy_from_slice(&header.start_unix_ms.to_le_bytes());

    let mut label_len = header.label.len().min(64);
    while !header.label.is_char_boundary(label_len) {
        label_len -= 1;
    }
    bytes[64..64 + label_len].copy_from_slice(&header.label.as_bytes()[..label_len]);
    bytes
}

/// Where the header has the number of records that are missing. The writer knows it at the end, and
/// an older file has 0 there.
pub const LOST_OFFSET: usize = 60;

/// The records that are missing in the file, by its header.
pub fn decode_lost(header: &HeaderBytes) -> u32 {
    read_u32(header, LOST_OFFSET)
}

/// Decodes and validates a 128-byte header, naming the byte offset on failure.
pub fn decode_header(bytes: &[u8]) -> Result<PositionLogHeader> {
    if bytes.len() < MAGIC.len() {
        return Err(Error::Truncated {
            offset: 0,
            expected: HEADER_SIZE,
            found: bytes.len(),
        });
    }
    if bytes[0..8] != MAGIC {
        return Err(Error::BadMagic { offset: 0 });
    }
    if bytes.len() < 10 {
        return Err(Error::Truncated {
            offset: 0,
            expected: HEADER_SIZE,
            found: bytes.len(),
        });
    }
    let version = read_u16(bytes, 8);
    if version != FORMAT_VERSION {
        return Err(Error::UnsupportedFormatVersion {
            found: version,
            expected: FORMAT_VERSION,
            offset: 8,
        });
    }
    if bytes.len() < HEADER_SIZE {
        return Err(Error::Truncated {
            offset: 0,
            expected: HEADER_SIZE,
            found: bytes.len(),
        });
    }

    let role = SampleRole::from_byte(bytes[10]).ok_or(Error::InvalidHeader {
        offset: 10,
        reason: "role byte is not 0 (observer) or 1 (owner)",
    })?;
    let pe_timestamp = read_u32(bytes, 20);
    let image_hash = read_image_hash(bytes, 24);
    let game_build = if pe_timestamp == 0 && image_hash == [0u8; 12] {
        None
    } else {
        Some(BuildId {
            pe_timestamp,
            image_hash,
        })
    };
    let raw_label = &bytes[64..128];
    let label_end = raw_label
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(raw_label.len());
    let label = String::from_utf8_lossy(&raw_label[..label_end]).into_owned();

    Ok(PositionLogHeader {
        role,
        protocol_version: read_u32(bytes, 12),
        tick_rate_hz: read_u32(bytes, 16),
        game_build,
        first_tick: read_u32(bytes, 36),
        session: SessionId(read_u64(bytes, 40)),
        peer: PeerId(read_u16(bytes, 48)),
        start_unix_ms: read_i64(bytes, 52),
        label,
    })
}

/// Encodes any record into its kind's 32-byte layout.
#[inline]
pub fn encode_record(record: &Record) -> RecordBytes {
    match record {
        Record::Sample(sample) => encode_sample(sample),
        Record::Event(event) => encode_event(event),
        Record::Clock(clock) => encode_clock(clock),
    }
}

/// Decodes one record starting at `bytes` and located at file `offset`.
///
/// `bytes.len()` must be at least [`RECORD_SIZE`]; a shorter slice returns
/// [`Error::Truncated`] naming `offset`.
pub fn decode_record(bytes: &[u8], offset: u64) -> Result<Record> {
    if bytes.len() < RECORD_SIZE {
        return Err(Error::Truncated {
            offset,
            expected: RECORD_SIZE,
            found: bytes.len(),
        });
    }
    match bytes[0] {
        SAMPLE_KIND => Ok(Record::Sample(decode_sample(&bytes[..RECORD_SIZE]))),
        EVENT_KIND => decode_event(&bytes[..RECORD_SIZE], offset).map(Record::Event),
        CLOCK_KIND => Ok(Record::Clock(decode_clock(&bytes[..RECORD_SIZE]))),
        kind => Err(Error::UnknownRecordKind { kind, offset }),
    }
}

/// Encodes a `SAMPLE` record into its 32-byte layout.
#[inline]
pub fn encode_sample(sample: &Sample) -> RecordBytes {
    let mut bytes = [0u8; RECORD_SIZE];
    bytes[0] = SAMPLE_KIND;
    bytes[1] = sample.flags.bits();
    bytes[2] = sample.seat;
    bytes[4..8].copy_from_slice(&sample.tick.to_le_bytes());
    bytes[8..12].copy_from_slice(&sample.entity_index.to_le_bytes());
    bytes[12..16].copy_from_slice(&sample.entity_generation.to_le_bytes());
    bytes[16..20].copy_from_slice(&sample.position[0].to_le_bytes());
    bytes[20..24].copy_from_slice(&sample.position[1].to_le_bytes());
    bytes[24..28].copy_from_slice(&sample.position[2].to_le_bytes());
    bytes[28..30].copy_from_slice(&encode_heading(sample.heading_rad).to_le_bytes());
    bytes[30..32].copy_from_slice(&encode_speed(sample.speed_mps).to_le_bytes());
    bytes
}

/// Decodes a `SAMPLE` record from its 32-byte slice.
#[inline]
fn decode_sample(bytes: &[u8]) -> Sample {
    Sample {
        tick: read_u32(bytes, 4),
        entity_index: read_u32(bytes, 8),
        entity_generation: read_u32(bytes, 12),
        flags: SampleFlags::from_bits(bytes[1]),
        seat: bytes[2],
        position: [
            read_f32(bytes, 16),
            read_f32(bytes, 20),
            read_f32(bytes, 24),
        ],
        heading_rad: decode_heading(read_u16(bytes, 28)),
        speed_mps: decode_speed(read_u16(bytes, 30)),
    }
}

/// Encodes an `EVENT` record into its 32-byte layout.
#[inline]
pub fn encode_event(event: &EventSample) -> RecordBytes {
    let mut bytes = [0u8; RECORD_SIZE];
    bytes[0] = EVENT_KIND;
    bytes[1] = event.event.to_byte();
    bytes[4..8].copy_from_slice(&event.tick.to_le_bytes());
    bytes[8..12].copy_from_slice(&event.entity_index.to_le_bytes());
    bytes[12..16].copy_from_slice(&event.entity_generation.to_le_bytes());
    bytes[16..24].copy_from_slice(&event.other_peer.to_le_bytes());
    bytes
}

fn decode_event(bytes: &[u8], offset: u64) -> Result<EventSample> {
    let event = EventKind::from_byte(bytes[1]).ok_or(Error::UnknownEventKind {
        event: bytes[1],
        offset,
    })?;
    Ok(EventSample {
        event,
        tick: read_u32(bytes, 4),
        entity_index: read_u32(bytes, 8),
        entity_generation: read_u32(bytes, 12),
        other_peer: read_u64(bytes, 16),
    })
}

/// Encodes a `CLOCK` record into its 32-byte layout.
#[inline]
pub fn encode_clock(clock: &ClockSample) -> RecordBytes {
    let mut bytes = [0u8; RECORD_SIZE];
    bytes[0] = CLOCK_KIND;
    bytes[4..8].copy_from_slice(&clock.tick.to_le_bytes());
    bytes[8..16].copy_from_slice(&clock.offset_us.to_le_bytes());
    bytes[16..18].copy_from_slice(&clock.rtt_us.to_le_bytes());
    bytes[18..20].copy_from_slice(&clock.uncertainty_us.to_le_bytes());
    bytes[24..32].copy_from_slice(&clock.local_monotonic_us.to_le_bytes());
    bytes
}

fn decode_clock(bytes: &[u8]) -> ClockSample {
    ClockSample {
        tick: read_u32(bytes, 4),
        offset_us: read_i64(bytes, 8),
        rtt_us: read_u16(bytes, 16),
        uncertainty_us: read_u16(bytes, 18),
        local_monotonic_us: read_u64(bytes, 24),
    }
}

/// Quantizes a heading in radians to the 16-bit wire unit.
#[inline]
pub fn encode_heading(heading_rad: f32) -> u16 {
    if !heading_rad.is_finite() {
        return 0;
    }
    let normalized = heading_rad.rem_euclid(TAU);
    let scaled = (normalized * HEADING_SCALE).round();
    (scaled as i64).rem_euclid(65536) as u16
}

/// Decodes the 16-bit heading wire unit back to radians.
#[inline]
pub fn decode_heading(raw: u16) -> f32 {
    f32::from(raw) / HEADING_SCALE
}

/// Quantizes speed in metres per second to cm/s, clamped to the `u16` range.
#[inline]
pub fn encode_speed(speed_mps: f32) -> u16 {
    if !speed_mps.is_finite() {
        return 0;
    }
    (speed_mps * 100.0).round().clamp(0.0, f32::from(u16::MAX)) as u16
}

/// Decodes speed in cm/s back to metres per second.
#[inline]
pub fn decode_speed(raw: u16) -> f32 {
    f32::from(raw) / 100.0
}

#[inline]
fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

#[inline]
fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

#[inline]
fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
        bytes[offset + 4],
        bytes[offset + 5],
        bytes[offset + 6],
        bytes[offset + 7],
    ])
}

#[inline]
fn read_i64(bytes: &[u8], offset: usize) -> i64 {
    i64::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
        bytes[offset + 4],
        bytes[offset + 5],
        bytes[offset + 6],
        bytes[offset + 7],
    ])
}

#[inline]
fn read_f32(bytes: &[u8], offset: usize) -> f32 {
    f32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

#[inline]
fn read_image_hash(bytes: &[u8], offset: usize) -> [u8; 12] {
    let mut hash = [0u8; 12];
    hash.copy_from_slice(&bytes[offset..offset + 12]);
    hash
}
