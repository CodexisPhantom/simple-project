//! The echo datagram: the server's view of the client's own entities, server
//! to client at 30 Hz (networking.md §5.2).

use sixm_common::Tick;

use crate::bitbuf::{BitReader, BitWriter};
use crate::datagram::{DatagramDecoder, DatagramEncoder, DatagramHeader, DatagramKind, Fields};
use crate::error::Result;
use crate::snapshot::SnapshotSeq;

const INPUT_SEQ_BITS: u8 = 16;

/// The header of an echo datagram.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EchoHeader {
    /// Server tick the state was read at.
    pub tick: Tick,
    /// The newest snapshot the server knows the client applied.
    pub ack_snapshot_seq: SnapshotSeq,
    /// Low 16 bits of the newest [`InputFrame::tick`](crate::InputFrame::tick)
    /// the server applied.
    pub ack_input_seq: u16,
}

/// Writes an echo datagram.
pub type EchoEncoder<'a> = DatagramEncoder<'a, EchoHeader>;
/// Reads an echo datagram.
pub type EchoDecoder<'a> = DatagramDecoder<'a, EchoHeader>;

impl DatagramHeader for EchoHeader {
    const KIND: DatagramKind = DatagramKind::Echo;
}

impl Fields for EchoHeader {
    const COUNT_BITS: u8 = 8;

    fn write(&self, out: &mut BitWriter<'_>) -> Result<()> {
        out.write_bits(self.tick.0, 32)?;
        self.ack_snapshot_seq.write(out)?;
        out.write_bits(u32::from(self.ack_input_seq), INPUT_SEQ_BITS)
    }

    fn read(input: &mut BitReader<'_>) -> Result<Self> {
        Ok(Self {
            tick: Tick(input.read_bits(32)?),
            ack_snapshot_seq: SnapshotSeq::read(input)?,
            ack_input_seq: input.read_bits(INPUT_SEQ_BITS)? as u16,
        })
    }
}
