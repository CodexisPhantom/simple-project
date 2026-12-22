//! The state update datagram: the owner's upload, client to server at 30 Hz
//! (networking.md §5.2).

use std::f32::consts::TAU;

use sixm_common::Tick;

use crate::bitbuf::{BitReader, BitWriter};
use crate::datagram::{DatagramDecoder, DatagramEncoder, DatagramHeader, DatagramKind, Fields};
use crate::error::Result;
use crate::quant::CoordCodec;
use crate::snapshot::SnapshotSeq;

/// Movement axis: 10 bits signed at 1/512 of full deflection.
const MOVE_AXIS: CoordCodec = CoordCodec {
    bits: 10,
    range: 1.0,
};
/// Camera angle: 12 bits signed at 1/2048 turn.
const CAMERA: CoordCodec = CoordCodec {
    bits: 12,
    range: TAU,
};
const BUTTON_BITS: u8 = 16;

/// One tick of player input, 92 bits on the wire.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InputFrame {
    /// Movement stick, each axis in `-1.0..1.0`.
    pub move_axis: [f32; 2],
    /// Camera angles in radians, each within one turn of zero.
    pub camera: [f32; 2],
    /// Pressed buttons, one bit each.
    pub buttons: u16,
    /// The client's input tick; its low 16 bits come back in the echo.
    pub tick: Tick,
}

impl InputFrame {
    fn write(&self, out: &mut BitWriter<'_>) -> Result<()> {
        for axis in self.move_axis {
            out.write_signed(MOVE_AXIS.encode(axis), MOVE_AXIS.bits)?;
        }
        for angle in self.camera {
            out.write_signed(CAMERA.encode(angle), CAMERA.bits)?;
        }
        out.write_bits(u32::from(self.buttons), BUTTON_BITS)?;
        out.write_bits(self.tick.0, 32)
    }

    fn read(input: &mut BitReader<'_>) -> Result<Self> {
        let mut signed =
            |codec: CoordCodec| input.read_signed(codec.bits).map(|code| codec.decode(code));
        Ok(Self {
            move_axis: [signed(MOVE_AXIS)?, signed(MOVE_AXIS)?],
            camera: [signed(CAMERA)?, signed(CAMERA)?],
            buttons: input.read_bits(BUTTON_BITS)? as u16,
            tick: Tick(input.read_bits(32)?),
        })
    }
}

/// The snapshots a client applied: the newest and the seven before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AckWindow {
    /// The newest applied sequence; meaningless while `bits` is zero.
    pub newest: SnapshotSeq,
    /// Bit `i` is set when `newest - i` was applied, so bit 0 is `newest`
    /// itself and zero means nothing was applied yet.
    pub bits: u8,
}

impl AckWindow {
    /// Records that `seq` was applied. A sequence that already left the window
    /// is ignored.
    pub fn record(&mut self, seq: SnapshotSeq) {
        if self.bits == 0 {
            *self = Self {
                newest: seq,
                bits: 1,
            };
        } else if seq.is_newer_than(self.newest) {
            let distance = u32::from(seq.0.wrapping_sub(self.newest.0));
            self.bits = self.bits.checked_shl(distance).unwrap_or(0) | 1;
            self.newest = seq;
        } else {
            self.bits |= self.bit(seq);
        }
    }

    /// Whether `seq` is acked by this window.
    pub fn contains(&self, seq: SnapshotSeq) -> bool {
        self.bits & self.bit(seq) != 0
    }

    /// The window bit of `seq`, or zero when it lies outside the window.
    fn bit(&self, seq: SnapshotSeq) -> u8 {
        let behind = u32::from(self.newest.0.wrapping_sub(seq.0));
        1u8.checked_shl(behind).unwrap_or(0)
    }
}

/// The header of a state update datagram.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StateUpdateHeader {
    /// Client tick the state was read at.
    pub tick: Tick,
    /// Snapshots the client applied.
    pub ack: AckWindow,
    /// The input of this tick.
    pub input: InputFrame,
}

/// Writes a state update datagram.
pub type StateUpdateEncoder<'a> = DatagramEncoder<'a, StateUpdateHeader>;
/// Reads a state update datagram.
pub type StateUpdateDecoder<'a> = DatagramDecoder<'a, StateUpdateHeader>;

impl DatagramHeader for StateUpdateHeader {
    const KIND: DatagramKind = DatagramKind::StateUpdate;
}

impl Fields for StateUpdateHeader {
    const COUNT_BITS: u8 = 8;

    fn write(&self, out: &mut BitWriter<'_>) -> Result<()> {
        out.write_bits(self.tick.0, 32)?;
        self.ack.newest.write(out)?;
        out.write_bits(u32::from(self.ack.bits), 8)?;
        self.input.write(out)
    }

    fn read(input: &mut BitReader<'_>) -> Result<Self> {
        Ok(Self {
            tick: Tick(input.read_bits(32)?),
            ack: AckWindow {
                newest: SnapshotSeq::read(input)?,
                bits: input.read_bits(8)? as u8,
            },
            input: InputFrame::read(input)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::AckWindow;
    use crate::snapshot::SnapshotSeq;

    fn acked(window: AckWindow) -> Vec<u16> {
        (0..=u16::MAX)
            .filter(|&seq| window.contains(SnapshotSeq(seq)))
            .collect()
    }

    fn window(seqs: &[u16]) -> AckWindow {
        let mut window = AckWindow::default();
        for &seq in seqs {
            window.record(SnapshotSeq(seq));
        }
        window
    }

    #[test]
    fn ack_window_wraps_at_sixteen_bits() {
        let window = window(&[u16::MAX, 0]);
        assert_eq!(window.newest, SnapshotSeq(0));
        assert_eq!(acked(window), [0, u16::MAX]);
    }

    #[test]
    fn an_empty_window_acks_nothing() {
        assert_eq!(acked(AckWindow::default()), []);
    }

    #[test]
    fn late_and_lost_sequences_keep_the_right_set() {
        assert_eq!(acked(window(&[10, 12, 11])), [10, 11, 12]);
        assert_eq!(acked(window(&[10, 17])), [10, 17]);
        assert_eq!(acked(window(&[10, 18])), [18]);
        assert_eq!(acked(window(&[10, 1000])), [1000]);
        assert_eq!(acked(window(&[18, 10])), [18]);
    }
}
