//! The snapshot datagram: remote entities, server to client at 20 Hz
//! (networking.md §5.2).

use sixm_common::Tick;

use crate::bitbuf::{BitReader, BitWriter};
use crate::datagram::{DatagramDecoder, DatagramEncoder, DatagramHeader, DatagramKind, Fields};
use crate::error::{Error, Result};

/// A 16-bit snapshot serial number, compared with wrap-around.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SnapshotSeq(pub u16);

impl SnapshotSeq {
    pub(crate) const BITS: u8 = 16;

    /// The sequence that follows this one.
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }

    /// Whether this sequence is ahead of `other` by less than half the range
    /// (RFC 1982). Exactly half the range apart, neither is newer.
    pub const fn is_newer_than(self, other: Self) -> bool {
        self.0.wrapping_sub(other.0) as i16 > 0
    }

    pub(crate) fn write(self, out: &mut BitWriter<'_>) -> Result<()> {
        out.write_bits(u32::from(self.0), Self::BITS)
    }

    pub(crate) fn read(input: &mut BitReader<'_>) -> Result<Self> {
        input.read_bits(Self::BITS).map(|raw| Self(raw as u16))
    }
}

/// The header of a snapshot datagram.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapshotHeader {
    /// Server tick the state was read at.
    pub tick: Tick,
    /// This snapshot; datagrams of one snapshot share it.
    pub seq: SnapshotSeq,
    /// The acked snapshot the records are encoded against. `None`, a full
    /// snapshot, travels as `baseline_seq == seq`: a snapshot is never its own
    /// baseline, and the header has no spare presence bit.
    pub baseline: Option<SnapshotSeq>,
    /// Which datagram of the snapshot this is, from 0, at most [`MAX_PART`](Self::MAX_PART).
    pub part: u8,
    /// Whether it is the last one. A writer learns that once the datagram is filled, see
    /// [`set_last`](crate::DatagramEncoder::set_last).
    pub is_last: bool,
}

impl SnapshotHeader {
    const PART_BITS: u8 = 7;
    /// The highest part there is: a snapshot has at most 128 datagrams.
    pub const MAX_PART: u8 = (1 << Self::PART_BITS) - 1;
}

/// Which datagrams of one snapshot arrived. A receiver acks a snapshot only once all did: the
/// sender encodes later ones against what was acked, and cannot tell which records a lost datagram
/// had.
///
/// The numbers come from the network. Ones that contradict each other never complete a snapshot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnapshotParts {
    /// Bit `i` is part `i`.
    seen: u128,
    /// The parts that said they are the last one.
    last: u128,
}

impl SnapshotParts {
    /// Whether `part` arrived before.
    pub fn has(&self, part: u8) -> bool {
        self.seen & Self::bit(part) != 0
    }

    /// Notes that `part` arrived, and whether the snapshot is complete with it: one part said it
    /// is the last, and it and every part before it are all there is.
    pub fn add(&mut self, part: u8, is_last: bool) -> bool {
        let bit = Self::bit(part);
        self.seen |= bit;
        if is_last {
            self.last |= bit;
        }
        self.last.is_power_of_two() && self.seen == (self.last | (self.last - 1))
    }

    /// No bit for a part beyond the highest.
    fn bit(part: u8) -> u128 {
        1_u128.checked_shl(u32::from(part)).unwrap_or(0)
    }
}

/// Writes a snapshot datagram.
pub type SnapshotEncoder<'a> = DatagramEncoder<'a, SnapshotHeader>;
/// Reads a snapshot datagram.
pub type SnapshotDecoder<'a> = DatagramDecoder<'a, SnapshotHeader>;

impl DatagramHeader for SnapshotHeader {
    const KIND: DatagramKind = DatagramKind::Snapshot;
}

impl Fields for SnapshotHeader {
    const COUNT_BITS: u8 = 12;

    fn write(&self, out: &mut BitWriter<'_>) -> Result<()> {
        if self.baseline == Some(self.seq) {
            return Err(Error::SelfBaseline { seq: self.seq.0 });
        }
        out.write_bits(self.tick.0, 32)?;
        self.seq.write(out)?;
        self.baseline.unwrap_or(self.seq).write(out)?;
        out.write_bits(u32::from(self.part.min(Self::MAX_PART)), Self::PART_BITS)?;
        // Right before the record count, where `set_last` finds it.
        out.write_bits(u32::from(self.is_last), 1)
    }

    fn read(input: &mut BitReader<'_>) -> Result<Self> {
        let tick = Tick(input.read_bits(32)?);
        let seq = SnapshotSeq::read(input)?;
        let baseline = SnapshotSeq::read(input)?;
        let part = input.read_bits(Self::PART_BITS)? as u8;
        let is_last = input.read_bits(1)? != 0;
        Ok(Self {
            tick,
            seq,
            baseline: (baseline != seq).then_some(baseline),
            part,
            is_last,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{SnapshotParts, SnapshotSeq};

    fn complete(parts: &[(u8, bool)]) -> Vec<bool> {
        let mut seen = SnapshotParts::default();
        parts
            .iter()
            .map(|&(part, is_last)| seen.add(part, is_last))
            .collect()
    }

    #[test]
    fn a_snapshot_is_complete_with_every_part_up_to_the_last() {
        assert_eq!(complete(&[(0, true)]), [true]);
        // In any order, and again.
        assert_eq!(
            complete(&[(2, true), (0, false), (0, false), (1, false), (2, true)]),
            [false, false, false, true, true]
        );
        assert_eq!(complete(&[(127, true)]), [false]);
        let all: Vec<_> = (0..128).map(|part| (part, part == 127)).collect();
        assert_eq!(complete(&all).last(), Some(&true));
    }

    #[test]
    fn parts_that_contradict_each_other_complete_nothing() {
        // Two last ones.
        assert_eq!(complete(&[(1, true), (2, true), (0, false)]), [false; 3]);
        // A part after the last one.
        assert_eq!(complete(&[(2, false), (1, true), (0, false)]), [false; 3]);
        // Numbers no datagram can have are no part at all.
        assert_eq!(complete(&[(128, true), (255, false)]), [false; 2]);
    }

    #[test]
    fn sequence_order_wraps() {
        let (last, first) = (SnapshotSeq(u16::MAX), SnapshotSeq(0));
        assert_eq!(last.next(), first);
        assert!(first.is_newer_than(last));
        assert!(!last.is_newer_than(first));
        assert!(!first.is_newer_than(first));
        assert!(SnapshotSeq(0x7fff).is_newer_than(first));
        assert!(!SnapshotSeq(0x8000).is_newer_than(first));
        assert!(!first.is_newer_than(SnapshotSeq(0x8000)));
    }
}
