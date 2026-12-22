//! LSB-first bit writer and reader (networking.md §5.1).
//!
//! Values are written low bit first into increasing bit positions of the caller's buffer:
//! bit 0 of the first value lands in bit 0 of byte 0, and the next bit lands in bit 1 of
//! byte 0. A multi-byte value continues into the next byte in little-endian order. The
//! trailing unused bits of a partial last byte are always zero, so [`BitWriter::finish`]
//! and [`BitReader::new`] agree byte for byte. No method allocates.

use crate::error::{Error, Result};

/// Writes unsigned fields of 1–32 bits and two's-complement signed fields into a borrowed
/// buffer (networking.md §5.1).
///
/// The buffer is laid out lazily: only bytes touched by a write are modified, and the
/// untouched high bits of a partial byte are kept zero.
#[derive(Debug)]
pub struct BitWriter<'a> {
    buf: &'a mut [u8],
    bit_len: usize,
}

impl<'a> BitWriter<'a> {
    /// Creates a writer over `buf` with zero bits written.
    #[inline]
    pub fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, bit_len: 0 }
    }

    /// Writes the low `bits` bits of `value`, least significant bit first.
    ///
    /// Returns [`Error::InvalidBitWidth`] when `bits` is not in `1..=32`, and
    /// [`Error::BufferTooSmall`] without modifying the writer when the buffer cannot hold
    /// the field. Bits above `bits` in `value` are ignored.
    #[inline]
    pub fn write_bits(&mut self, value: u32, bits: u8) -> Result<()> {
        if !(1..=32).contains(&bits) {
            return Err(Error::InvalidBitWidth { bits });
        }
        let width = usize::from(bits);
        let end = self.bit_len.saturating_add(width);
        if end > self.buf.len().saturating_mul(8) {
            return Err(Error::BufferTooSmall {
                needed: end.div_ceil(8),
                capacity: self.buf.len(),
            });
        }

        if self.bit_len.is_multiple_of(8) {
            let byte_index = self.bit_len / 8;
            match bits {
                8 => {
                    self.buf[byte_index] = value as u8;
                    self.bit_len = end;
                    return Ok(());
                }
                16 => {
                    let raw = (value as u16).to_le_bytes();
                    self.buf[byte_index] = raw[0];
                    self.buf[byte_index + 1] = raw[1];
                    self.bit_len = end;
                    return Ok(());
                }
                24 => {
                    self.buf[byte_index] = value as u8;
                    self.buf[byte_index + 1] = (value >> 8) as u8;
                    self.buf[byte_index + 2] = (value >> 16) as u8;
                    self.bit_len = end;
                    return Ok(());
                }
                32 => {
                    let raw = value.to_le_bytes();
                    self.buf[byte_index] = raw[0];
                    self.buf[byte_index + 1] = raw[1];
                    self.buf[byte_index + 2] = raw[2];
                    self.buf[byte_index + 3] = raw[3];
                    self.bit_len = end;
                    return Ok(());
                }
                _ => {}
            }
        }

        let mut remaining = value & bit_mask(bits);
        let mut remaining_bits = bits;
        while remaining_bits > 0 {
            let byte_index = self.bit_len / 8;
            let bit_offset = (self.bit_len % 8) as u8;
            let take = remaining_bits.min(8 - bit_offset);
            let chunk = remaining & bit_mask(take);
            let low_mask = ((1u16 << bit_offset) - 1) as u8;
            let existing_low = self.buf[byte_index] & low_mask;
            self.buf[byte_index] = existing_low | ((chunk as u8) << bit_offset);
            remaining >>= take;
            remaining_bits -= take;
            self.bit_len += usize::from(take);
        }
        Ok(())
    }

    /// Writes the low `bits` bits of `value` as a two's-complement signed integer.
    ///
    /// The range for a signed field of `bits` bits is `-2^(bits-1)..=2^(bits-1)-1`;
    /// callers are responsible for keeping `value` in range, and out-of-range values have
    /// their high bits truncated exactly as in two's-complement casting.
    #[inline]
    pub fn write_signed(&mut self, value: i32, bits: u8) -> Result<()> {
        self.write_bits(value as u32, bits)
    }

    /// Writes every byte in `bytes` in order, continuing at the current bit position.
    ///
    /// When the writer is byte-aligned the bytes are copied directly; otherwise each byte
    /// is appended as eight LSB-first bits. Returns [`Error::BufferTooSmall`] without
    /// modifying the writer when the buffer cannot hold the bytes.
    #[inline]
    pub fn write_bytes(&mut self, bytes: &[u8]) -> Result<()> {
        let width = bytes.len().saturating_mul(8);
        let end = self.bit_len.saturating_add(width);
        if end > self.buf.len().saturating_mul(8) {
            return Err(Error::BufferTooSmall {
                needed: end.div_ceil(8),
                capacity: self.buf.len(),
            });
        }

        if self.bit_len.is_multiple_of(8) {
            let byte_index = self.bit_len / 8;
            self.buf[byte_index..byte_index + bytes.len()].copy_from_slice(bytes);
            self.bit_len = end;
        } else {
            for &byte in bytes {
                self.write_bits(u32::from(byte), 8)?;
            }
        }
        Ok(())
    }

    /// Number of bits written so far.
    #[inline]
    pub fn bit_len(&self) -> u32 {
        u32::try_from(self.bit_len).unwrap_or(u32::MAX)
    }

    /// Bits left before the buffer is full.
    #[inline]
    pub fn free_bits(&self) -> u32 {
        let free = self.buf.len().saturating_mul(8) - self.bit_len;
        u32::try_from(free).unwrap_or(u32::MAX)
    }

    /// Sets a field at bit `at` that was written as zero earlier, for a header
    /// value only known at the end. The bits must lie within the written part.
    pub(crate) fn fill_zeroed_bits(&mut self, at: u32, value: u32, bits: u8) {
        for bit in 0..usize::from(bits) {
            let position = at as usize + bit;
            debug_assert!(position < self.bit_len);
            self.buf[position / 8] |= (((value >> bit) & 1) as u8) << (position % 8);
        }
    }

    /// Finishes writing and returns the used bytes, including the partial last byte.
    ///
    /// The returned slice has `ceil(bit_len / 8)` bytes. Its unused trailing bits are zero.
    #[inline]
    pub fn finish(self) -> Result<&'a [u8]> {
        let len = self.bit_len.div_ceil(8);
        Ok(&self.buf[..len])
    }
}

/// Reads unsigned fields of 1–32 bits and two's-complement signed fields from a byte slice
/// (networking.md §5.1).
///
/// Every read either returns a value assembled from exactly the requested bits or fails
/// with [`Error::TruncatedBits`] without advancing the reader.
#[derive(Debug)]
pub struct BitReader<'a> {
    bytes: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    /// Creates a reader positioned at the first bit of `bytes`.
    #[inline]
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, bit_pos: 0 }
    }

    /// Number of unread bits left in the buffer, including the padding bits of the last
    /// byte.
    #[inline]
    pub fn bits_left(&self) -> u32 {
        let remaining = self
            .bytes
            .len()
            .saturating_mul(8)
            .saturating_sub(self.bit_pos);
        u32::try_from(remaining).unwrap_or(u32::MAX)
    }

    /// Reads `bits` bits, least significant bit first, into the low bits of the result.
    ///
    /// Returns [`Error::InvalidBitWidth`] when `bits` is not in `1..=32`, and
    /// [`Error::TruncatedBits`] without advancing the reader when fewer bits remain.
    #[inline]
    pub fn read_bits(&mut self, bits: u8) -> Result<u32> {
        if !(1..=32).contains(&bits) {
            return Err(Error::InvalidBitWidth { bits });
        }
        let width = usize::from(bits);
        let remaining = self
            .bytes
            .len()
            .saturating_mul(8)
            .saturating_sub(self.bit_pos);
        if remaining < width {
            return Err(Error::TruncatedBits {
                requested: u32::from(bits),
                remaining: u32::try_from(remaining).unwrap_or(u32::MAX),
            });
        }

        if self.bit_pos.is_multiple_of(8) {
            let byte_index = self.bit_pos / 8;
            let value = match bits {
                8 => Some(u32::from(self.bytes[byte_index])),
                16 => Some(u32::from(u16::from_le_bytes([
                    self.bytes[byte_index],
                    self.bytes[byte_index + 1],
                ]))),
                24 => Some(
                    u32::from(self.bytes[byte_index])
                        | (u32::from(self.bytes[byte_index + 1]) << 8)
                        | (u32::from(self.bytes[byte_index + 2]) << 16),
                ),
                32 => Some(u32::from_le_bytes([
                    self.bytes[byte_index],
                    self.bytes[byte_index + 1],
                    self.bytes[byte_index + 2],
                    self.bytes[byte_index + 3],
                ])),
                _ => None,
            };
            if let Some(value) = value {
                self.bit_pos += width;
                return Ok(value);
            }
        }

        let mut result = 0u32;
        let mut shift = 0u32;
        let mut remaining_bits = bits;
        let mut pos = self.bit_pos;
        while remaining_bits > 0 {
            let byte_index = pos / 8;
            let bit_offset = (pos % 8) as u8;
            let take = remaining_bits.min(8 - bit_offset);
            let mask = bit_mask(take) as u8;
            let chunk = (self.bytes[byte_index] >> bit_offset) & mask;
            result |= u32::from(chunk) << shift;
            shift += u32::from(take);
            remaining_bits -= take;
            pos += usize::from(take);
        }
        self.bit_pos = pos;
        Ok(result)
    }

    /// Reads `bits` bits and sign-extends them from two's complement to `i32`.
    ///
    /// For example an 8-bit field holding `0x80` reads as `-128`. Returns the same errors
    /// as [`Self::read_bits`] without advancing the reader.
    #[inline]
    pub fn read_signed(&mut self, bits: u8) -> Result<i32> {
        let raw = self.read_bits(bits)?;
        let shift = 32 - u32::from(bits);
        Ok(((raw << shift) as i32) >> shift)
    }

    /// Reads `out.len()` bytes in order, continuing at the current bit position.
    ///
    /// When the reader is byte-aligned the bytes are copied directly; otherwise each byte
    /// is assembled from eight LSB-first bits. Returns [`Error::TruncatedBits`] without
    /// advancing the reader when fewer than `out.len() * 8` bits remain.
    #[inline]
    pub fn read_bytes(&mut self, out: &mut [u8]) -> Result<()> {
        let requested = out.len().saturating_mul(8);
        let remaining = self
            .bytes
            .len()
            .saturating_mul(8)
            .saturating_sub(self.bit_pos);
        if requested > remaining {
            return Err(Error::TruncatedBits {
                requested: u32::try_from(requested).unwrap_or(u32::MAX),
                remaining: u32::try_from(remaining).unwrap_or(u32::MAX),
            });
        }

        if self.bit_pos.is_multiple_of(8) {
            let byte_index = self.bit_pos / 8;
            out.copy_from_slice(&self.bytes[byte_index..byte_index + out.len()]);
            self.bit_pos += requested;
        } else {
            for slot in out.iter_mut() {
                *slot = self.read_bits(8)? as u8;
            }
        }
        Ok(())
    }
}

fn bit_mask(bits: u8) -> u32 {
    if bits >= 32 {
        u32::MAX
    } else {
        (1u32 << bits) - 1
    }
}

#[cfg(test)]
mod tests {
    use super::{BitReader, BitWriter};
    use crate::Error;

    #[test]
    fn bitbuf_unsigned_roundtrips_every_width_1_to_32() {
        for bits in 1..=32u8 {
            let max = if bits == 32 {
                u32::MAX
            } else {
                (1u32 << bits) - 1
            };
            let samples = [
                0,
                1,
                max,
                max >> 1,
                0xAAAA_5555u32 & max,
                0x0123_4567u32 & max,
            ];
            for &value in &samples {
                let mut buf = [0u8; 8];
                let mut writer = BitWriter::new(&mut buf);
                writer
                    .write_bits(value, bits)
                    .expect("width 1..=32 fits in 8 bytes");
                assert_eq!(writer.bit_len(), u32::from(bits));
                let bytes = writer.finish().expect("finish succeeds");
                assert_eq!(bytes.len(), usize::from(bits).div_ceil(8));

                let mut reader = BitReader::new(bytes);
                assert_eq!(reader.read_bits(bits), Ok(value), "width {bits}");
                assert_eq!(reader.bits_left(), u32::from((8 - bits % 8) % 8));
            }
        }
    }

    #[test]
    fn bitbuf_writes_lsb_first_and_packs_across_bytes() {
        let mut buf = [0xFFu8; 4];
        let mut writer = BitWriter::new(&mut buf);
        writer.write_bits(0b101, 3).unwrap();
        writer.write_bits(0b11010, 5).unwrap();
        writer.write_bits(0xAB, 8).unwrap();
        writer.write_bits(0b11, 2).unwrap();
        writer.write_bits(0b0101, 4).unwrap();
        assert_eq!(writer.bit_len(), 22);
        let bytes = writer.finish().unwrap();
        assert_eq!(bytes.len(), 3);
        assert_eq!(bytes[0], 0b1101_0101);
        assert_eq!(bytes[1], 0xAB);
        assert_eq!(bytes[2], 0x17);

        let mut reader = BitReader::new(bytes);
        assert_eq!(reader.read_bits(3), Ok(0b101));
        assert_eq!(reader.read_bits(5), Ok(0b11010));
        assert_eq!(reader.read_bits(8), Ok(0xAB));
        assert_eq!(reader.read_bits(2), Ok(0b11));
        assert_eq!(reader.read_bits(4), Ok(0b0101));
        assert_eq!(reader.bits_left(), 2);
    }

    #[test]
    fn bitbuf_signed_roundtrips_and_sign_extends_most_negative() {
        for bits in 1..=32u8 {
            let min = if bits == 32 {
                i32::MIN
            } else {
                -(1i32 << (bits - 1))
            };
            let max = if bits == 32 {
                i32::MAX
            } else {
                (1i32 << (bits - 1)) - 1
            };
            for value in [min, max, -1, 0, 1] {
                if value < min || value > max {
                    continue;
                }
                let mut buf = [0u8; 4];
                let mut writer = BitWriter::new(&mut buf);
                writer.write_signed(value, bits).expect("signed field fits");
                let bytes = writer.finish().unwrap();
                let mut reader = BitReader::new(bytes);
                assert_eq!(reader.read_signed(bits), Ok(value), "width {bits}");
            }
            // The most negative value is the all-ones bits above its sign bit.
            let mut buf = [0u8; 4];
            let mut writer = BitWriter::new(&mut buf);
            writer.write_signed(min, bits).unwrap();
            let bytes = writer.finish().unwrap();
            let mut reader = BitReader::new(bytes);
            assert_eq!(reader.read_bits(bits), Ok((min as u32) & mask(bits)));
            let mut reader = BitReader::new(bytes);
            assert_eq!(reader.read_signed(bits), Ok(min));
        }
    }

    fn mask(bits: u8) -> u32 {
        if bits == 32 {
            u32::MAX
        } else {
            (1u32 << bits) - 1
        }
    }

    #[test]
    fn bitbuf_reader_rejects_truncated_reads_without_advancing() {
        let mut empty = BitReader::new(&[]);
        assert_eq!(empty.bits_left(), 0);
        assert_eq!(
            empty.read_bits(1),
            Err(Error::TruncatedBits {
                requested: 1,
                remaining: 0
            })
        );
        assert_eq!(empty.bits_left(), 0);

        let mut reader = BitReader::new(&[0b1010_1100]);
        assert_eq!(reader.read_bits(5), Ok(0b0_1100));
        assert_eq!(reader.bits_left(), 3);
        assert_eq!(
            reader.read_bits(4),
            Err(Error::TruncatedBits {
                requested: 4,
                remaining: 3
            })
        );
        assert_eq!(reader.bits_left(), 3);
        assert_eq!(reader.read_bits(3), Ok(0b101));

        let mut reader = BitReader::new(&[1, 2]);
        let mut out = [0u8; 3];
        assert_eq!(
            reader.read_bytes(&mut out),
            Err(Error::TruncatedBits {
                requested: 24,
                remaining: 16
            })
        );
        assert_eq!(reader.bits_left(), 16);
        let mut two = [0u8; 2];
        reader.read_bytes(&mut two).unwrap();
        assert_eq!(two, [1, 2]);
        assert!(reader.read_signed(1).is_err());
    }

    #[test]
    fn bitbuf_writer_rejects_overflow_without_advancing() {
        let mut buf = [0u8; 1];
        let mut writer = BitWriter::new(&mut buf);
        writer.write_bits(0b101, 3).unwrap();
        assert_eq!(
            writer.write_bits(0xFF, 6),
            Err(Error::BufferTooSmall {
                needed: 2,
                capacity: 1
            })
        );
        assert_eq!(writer.bit_len(), 3);
        assert_eq!(
            writer.write_bytes(&[1]),
            Err(Error::BufferTooSmall {
                needed: 2,
                capacity: 1
            })
        );
        assert_eq!(writer.bit_len(), 3);
        assert_eq!(writer.write_bits(0b1, 1), Ok(()));
        assert_eq!(writer.finish().unwrap(), &[0b0000_1101]);
    }

    #[test]
    fn bitbuf_rejects_invalid_widths() {
        let mut buf = [0u8; 4];
        let mut writer = BitWriter::new(&mut buf);
        assert_eq!(
            writer.write_bits(1, 0),
            Err(Error::InvalidBitWidth { bits: 0 })
        );
        assert_eq!(
            writer.write_signed(-1, 33),
            Err(Error::InvalidBitWidth { bits: 33 })
        );
        assert_eq!(writer.bit_len(), 0);

        let mut reader = BitReader::new(&buf);
        assert_eq!(reader.read_bits(0), Err(Error::InvalidBitWidth { bits: 0 }));
        assert_eq!(
            reader.read_signed(33),
            Err(Error::InvalidBitWidth { bits: 33 })
        );
        assert_eq!(reader.bits_left(), 32);
    }

    #[test]
    fn bitbuf_writer_and_reader_stop_mid_byte() {
        let mut buf = [0u8; 4];
        let mut writer = BitWriter::new(&mut buf);
        writer.write_bits(0b1011, 4).unwrap();
        writer.write_signed(-2, 3).unwrap();
        assert_eq!(writer.bit_len(), 7);
        let bytes = writer.finish().unwrap();
        assert_eq!(bytes.len(), 1);
        // 4 bits 1011, then -2 in 3 bits is 110: 110_1011.
        assert_eq!(bytes[0], 0b110_1011);

        let mut reader = BitReader::new(bytes);
        assert_eq!(reader.read_bits(4), Ok(0b1011));
        assert_eq!(reader.read_signed(3), Ok(-2));
        assert_eq!(reader.bits_left(), 1);
        assert!(reader.read_bits(2).is_err());

        writer = BitWriter::new(&mut buf);
        writer.write_bits(0b1, 1).unwrap();
        writer.write_bits(0b10, 2).unwrap();
        let bytes = writer.finish().unwrap();
        assert_eq!(bytes, &[0b_101]);
        let mut reader = BitReader::new(bytes);
        assert_eq!(reader.read_bits(1), Ok(1));
        assert_eq!(reader.read_bits(2), Ok(2));
    }

    #[test]
    fn bitbuf_bytes_roundtrip_at_aligned_and_unaligned_offsets() {
        let payload = [0x12, 0x34, 0x56, 0x78];
        for lead_bits in [0u8, 3, 7] {
            let mut buf = [0u8; 8];
            let mut writer = BitWriter::new(&mut buf);
            if lead_bits > 0 {
                writer.write_bits(0b101, lead_bits).unwrap();
            }
            writer.write_bytes(&payload).unwrap();
            writer.write_bits(0b11, 2).unwrap();
            let bytes = writer.finish().unwrap();

            let mut reader = BitReader::new(bytes);
            if lead_bits > 0 {
                assert_eq!(reader.read_bits(lead_bits), Ok(0b101));
            }
            let mut out = [0u8; 4];
            reader.read_bytes(&mut out).unwrap();
            assert_eq!(out, payload);
            assert_eq!(reader.read_bits(2), Ok(0b11));
        }
    }

    #[test]
    fn bitbuf_empty_writer_finishes_empty() {
        let mut buf = [0xAAu8; 2];
        let writer = BitWriter::new(&mut buf);
        assert_eq!(writer.bit_len(), 0);
        assert_eq!(writer.finish().unwrap(), &[] as &[u8]);
    }
}
