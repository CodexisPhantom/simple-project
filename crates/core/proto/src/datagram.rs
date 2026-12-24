//! The frame every datagram shares: a 3-bit kind, the kind's own header, a
//! record count, padding to a whole byte, then the records (networking.md
//! §5.2).
//!
//! [`DatagramHeader`] holds what differs between the three kinds; the encoder
//! and the decoder are written once over it.

use std::marker::PhantomData;

use crate::bitbuf::{BitReader, BitWriter};
use crate::codes::{PedCodes, VehicleCodes};
use crate::error::{Error, Result};
use crate::handle::EntityHandle;
use crate::limits::MAX_RECORDS_PER_DATAGRAM;
use crate::record::{self, Baseline, Record};
use crate::snapshot::SnapshotHeader;
use crate::state::{PedState, VehicleState};

const KIND_BITS: u8 = 3;

/// The kind that starts every datagram.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DatagramKind {
    /// Client to server: the owner's upload.
    StateUpdate = 0,
    /// Server to client: remote entities.
    Snapshot = 1,
    /// Server to client: the client's own entities and acks.
    Echo = 2,
}

impl DatagramKind {
    /// The kind of a received datagram, to choose its decoder.
    pub fn of(bytes: &[u8]) -> Result<Self> {
        match BitReader::new(bytes).read_bits(KIND_BITS)? {
            0 => Ok(Self::StateUpdate),
            1 => Ok(Self::Snapshot),
            2 => Ok(Self::Echo),
            found => Err(Error::UnknownDatagramKind { found: found as u8 }),
        }
    }
}

mod sealed {
    use crate::bitbuf::{BitReader, BitWriter};
    use crate::error::Result;

    /// The fields between the kind and the record count.
    pub trait Fields: Sized {
        const COUNT_BITS: u8;
        fn write(&self, out: &mut BitWriter<'_>) -> Result<()>;
        fn read(input: &mut BitReader<'_>) -> Result<Self>;
    }
}
pub(crate) use sealed::Fields;

/// The header of one datagram kind.
pub trait DatagramHeader: Fields {
    /// The kind this header belongs to.
    const KIND: DatagramKind;
}

/// Writes one datagram into the caller's buffer, whose length is the size
/// budget.
#[derive(Debug)]
pub struct DatagramEncoder<'a, H> {
    out: BitWriter<'a>,
    count_at: u32,
    count: usize,
    header: PhantomData<H>,
}

impl<'a, H: DatagramHeader> DatagramEncoder<'a, H> {
    /// Starts a datagram with `header` and no records.
    pub fn new(buf: &'a mut [u8], header: &H) -> Result<Self> {
        let mut out = BitWriter::new(buf);
        out.write_bits(H::KIND as u32, KIND_BITS)?;
        header.write(&mut out)?;
        let count_at = out.bit_len();
        out.write_bits(0, H::COUNT_BITS)?;
        let padding = out.bit_len().next_multiple_of(8) - out.bit_len();
        if padding > 0 {
            out.write_bits(0, padding as u8)?;
        }
        Ok(Self {
            out,
            count_at,
            count: 0,
            header: PhantomData,
        })
    }

    /// Bits left for records.
    pub fn free_bits(&self) -> u32 {
        self.out.free_bits()
    }

    /// Appends a ped record, encoded against `base` or in full without one.
    ///
    /// Returns the state the receiver will hold. Keep that one, not `now`, as
    /// the next baseline: encoding against unquantized state would let the two
    /// ends drift apart. `None` means the record does not fit and nothing was
    /// written, so the caller starts the next datagram.
    pub fn write_ped(
        &mut self,
        handle: EntityHandle,
        now: &PedState,
        base: Option<&PedState>,
    ) -> Result<Option<PedState>> {
        let (now, base) = (PedCodes::of(now), base.map(PedCodes::of));
        let kept = self.write_ped_codes(handle, &now, base.as_ref());
        Ok(kept.map(|kept| kept.state()))
    }

    /// Appends a vehicle record; see [`write_ped`](Self::write_ped).
    pub fn write_vehicle(
        &mut self,
        handle: EntityHandle,
        now: &VehicleState,
        base: Option<&VehicleState>,
    ) -> Result<Option<VehicleState>> {
        let (now, base) = (VehicleCodes::of(now), base.map(VehicleCodes::of));
        let kept = self.write_vehicle_codes(handle, &now, base.as_ref());
        Ok(kept.map(|kept| kept.state()))
    }

    /// [`write_ped`](Self::write_ped) for states that are packed already.
    #[inline]
    pub fn write_ped_codes(
        &mut self,
        handle: EntityHandle,
        now: &PedCodes,
        base: Option<&PedCodes>,
    ) -> Option<PedCodes> {
        self.append(|out| record::write_ped(out, handle, now, base))
    }

    /// [`write_vehicle`](Self::write_vehicle) for states that are packed already.
    #[inline]
    pub fn write_vehicle_codes(
        &mut self,
        handle: EntityHandle,
        now: &VehicleCodes,
        base: Option<&VehicleCodes>,
    ) -> Option<VehicleCodes> {
        self.append(|out| record::write_vehicle(out, handle, now, base))
    }

    fn append<T>(&mut self, write: impl FnOnce(&mut BitWriter<'a>) -> Option<T>) -> Option<T> {
        if self.count == MAX_RECORDS_PER_DATAGRAM {
            return None;
        }
        let written = write(&mut self.out);
        self.count += usize::from(written.is_some());
        written
    }

    /// Fills in the record count and returns the datagram's bytes.
    pub fn finish(mut self) -> Result<&'a [u8]> {
        self.out
            .fill_zeroed_bits(self.count_at, self.count as u32, H::COUNT_BITS);
        self.out.finish()
    }
}

impl DatagramEncoder<'_, SnapshotHeader> {
    /// Says that this datagram is the last of its snapshot.
    pub fn set_last(&mut self) {
        self.out.fill_zeroed_bits(self.count_at - 1, 1, 1);
    }
}

/// Reads one datagram record by record.
///
/// The bytes come from the peer and are never trusted. A record that fails to
/// decode makes the rest of the datagram unreadable, so a caller must collect
/// the records and apply them only once [`next`](Self::next) returned `None`.
#[derive(Debug)]
pub struct DatagramDecoder<'a, H> {
    input: BitReader<'a>,
    header: H,
    remaining: usize,
}

impl<'a, H: DatagramHeader> DatagramDecoder<'a, H> {
    /// Reads the header. A record count above [`MAX_RECORDS_PER_DATAGRAM`] is
    /// refused before any record is read.
    pub fn new(bytes: &'a [u8]) -> Result<Self> {
        let found = DatagramKind::of(bytes)?;
        if found != H::KIND {
            return Err(Error::WrongDatagramKind {
                expected: H::KIND,
                found,
            });
        }
        let mut input = BitReader::new(bytes);
        input.read_bits(KIND_BITS)?;
        let header = H::read(&mut input)?;
        let remaining = input.read_bits(H::COUNT_BITS)? as usize;
        read_padding(&mut input)?;
        if remaining > MAX_RECORDS_PER_DATAGRAM {
            return Err(Error::TooManyRecords {
                count: remaining,
                max: MAX_RECORDS_PER_DATAGRAM,
            });
        }
        Ok(Self {
            input,
            header,
            remaining,
        })
    }

    /// The header.
    pub const fn header(&self) -> &H {
        &self.header
    }

    /// Records not read yet.
    pub const fn remaining(&self) -> usize {
        self.remaining
    }

    /// Reads the next record, or `None` once the datagram ended cleanly.
    ///
    /// `baseline` maps the record's handle to its kind and baseline state, and
    /// returns `None` for a handle the receiver does not know.
    pub fn next<'b>(
        &mut self,
        baseline: impl FnOnce(EntityHandle) -> Option<Baseline<'b>>,
    ) -> Result<Option<Record>> {
        if self.remaining == 0 {
            read_padding(&mut self.input)?;
            return match self.input.bits_left() {
                0 => Ok(None),
                bits => Err(Error::TrailingBits { bits }),
            };
        }
        let record = record::read_record(&mut self.input, baseline)?;
        self.remaining -= 1;
        Ok(Some(record))
    }
}

/// Consumes the padding up to the next whole byte, which must be zero so that
/// one datagram has one encoding.
fn read_padding(input: &mut BitReader<'_>) -> Result<()> {
    let padding = input.bits_left() % 8;
    if padding > 0 && input.read_bits(padding as u8)? != 0 {
        return Err(Error::TrailingBits { bits: padding });
    }
    Ok(())
}
