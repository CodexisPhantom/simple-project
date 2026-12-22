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
        self.baseline.unwrap_or(self.seq).write(out)
    }

    fn read(input: &mut BitReader<'_>) -> Result<Self> {
        let tick = Tick(input.read_bits(32)?);
        let seq = SnapshotSeq::read(input)?;
        let baseline = SnapshotSeq::read(input)?;
        Ok(Self {
            tick,
            seq,
            baseline: (baseline != seq).then_some(baseline),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::SnapshotSeq;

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
