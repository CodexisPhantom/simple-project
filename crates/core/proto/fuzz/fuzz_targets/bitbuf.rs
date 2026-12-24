#![no_main]

use libfuzzer_sys::fuzz_target;
use sixm_proto::{
    AngleCodec, BitReader, BitWriter, CoordCodec, MovementState, SnapshotDecoder, SnapshotParts,
    VelocityCodec,
};

// Fuzz target for the bit reader and the quantization decoders (M3-002, security.md §1).
//
// Random bytes go into `BitReader`: every read must either succeed or return a typed error,
// never panic or read out of bounds. Arbitrary 32-bit values derived from the same bytes go
// into every codec's `decode`, `encode` and `MovementState::from_wire`, and a writer/reader
// pair must round-trip every width without panicking.
fuzz_target!(|data: &[u8]| {
    // Every width 1..=32 over a fresh reader on the same bytes.
    for width in 1..=32u8 {
        let mut reader = BitReader::new(data);
        loop {
            let before = reader.bits_left();
            if before < u32::from(width) {
                assert!(reader.read_bits(width).is_err());
                assert_eq!(reader.bits_left(), before);
                break;
            }
            let value = reader.read_bits(width).expect("enough bits left");
            if width < 32 {
                assert!(value < (1u32 << width));
            }
            assert_eq!(reader.bits_left(), before - u32::from(width));
        }
        let mut signed = BitReader::new(data);
        while signed.bits_left() >= u32::from(width) {
            let _ = signed.read_signed(width).expect("enough bits left");
        }
    }

    // Arbitrary bytes as a byte-slice read and as a writer input.
    let mut bytes_reader = BitReader::new(data);
    let mut out = [0u8; 64];
    let n = data.len().min(out.len());
    if n > 0 {
        bytes_reader
            .read_bytes(&mut out[..n])
            .expect("bytes fit in data");
    }
    let mut write_buf = [0u8; 64];
    let mut writer = BitWriter::new(&mut write_buf);
    let _ = writer.write_bytes(data);
    let _ = writer.finish();

    // A writer/reader pair round-trips every width without panicking.
    let mut seed = [0u8; 4];
    let seed_len = data.len().min(seed.len());
    seed[..seed_len].copy_from_slice(&data[..seed_len]);
    let raw = u32::from_le_bytes(seed);
    let mut roundtrip_buf = [0u8; 132];
    let mut roundtrip_writer = BitWriter::new(&mut roundtrip_buf);
    for width in 1..=32u8 {
        roundtrip_writer
            .write_bits(raw, width)
            .expect("buffer holds every width");
        roundtrip_writer
            .write_signed(raw as i32, width)
            .expect("buffer holds every width");
    }
    let encoded = roundtrip_writer.finish().expect("finish after writes");
    let mut roundtrip_reader = BitReader::new(encoded);
    for width in 1..=32u8 {
        let mask = if width == 32 {
            u32::MAX
        } else {
            (1u32 << width) - 1
        };
        assert_eq!(
            roundtrip_reader
                .read_bits(width)
                .expect("written width fits"),
            raw & mask
        );
        let expected_signed = if width == 32 {
            raw as i32
        } else {
            let shift = 32 - u32::from(width);
            (((raw & mask) << shift) as i32) >> shift
        };
        assert_eq!(
            roundtrip_reader
                .read_signed(width)
                .expect("written width fits"),
            expected_signed
        );
    }

    // Decode arbitrary raw values through every codec and every movement code.
    for chunk in data.chunks(4) {
        let mut raw_bytes = [0u8; 4];
        raw_bytes[..chunk.len()].copy_from_slice(chunk);
        let raw = u32::from_le_bytes(raw_bytes);
        let signed = raw as i32;
        let float = f32::from_bits(raw);

        for codec in [
            CoordCodec::PED_REL,
            CoordCodec::VEHICLE_REL,
            CoordCodec::ABSOLUTE,
        ] {
            let _ = codec.decode(signed);
            let _ = codec.decode(codec.encode(float));
            let _ = codec.encode(codec.decode(signed));
        }
        for codec in [AngleCodec::PED_YAW, AngleCodec::VEHICLE] {
            let _ = codec.decode(raw);
            let _ = codec.decode(codec.encode(float));
            let _ = codec.encode(codec.decode(raw));
        }
        let velocity = VelocityCodec::VEHICLE;
        let _ = velocity.decode(signed);
        let _ = velocity.decode(velocity.encode(float));
        let _ = velocity.encode(velocity.decode(signed));
    }
    for &byte in data {
        let _ = MovementState::from_wire(byte & 0x1F);
    }
    // Which part of a snapshot a datagram says it is, and whether the last, into what a client
    // keeps track of them with: from a header, and every pair of bytes as one.
    let mut parts = SnapshotParts::default();
    if let Ok(decoder) = SnapshotDecoder::new(data) {
        let header = decoder.header();
        parts.add(header.part, header.is_last);
    }
    for pair in data.chunks_exact(2) {
        let complete = parts.add(pair[0], pair[1] & 1 != 0);
        assert!(pair[0] >= 128 || parts.has(pair[0]), "{complete}");
    }
    // Empty input still reaches the bit reader without a read.
    assert_eq!(BitReader::new(&[]).bits_left(), 0);
});
