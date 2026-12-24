//! The snapshot of one client: a header and one record per entity it sees, spread over as many
//! datagrams as that takes (networking.md §5.2, §6).

use sixm_common::{EntityId, Tick};
use sixm_proto::{
    CoordCodec, EntityHandle, HandleTable, MAX_DATAGRAM_PAYLOAD, Result, SnapshotEncoder,
    SnapshotHeader, SnapshotSeq,
};
use sixm_world::{EntityKind, World};

use crate::config::{MIN_DATAGRAM_PAYLOAD, SnapshotConfig};
use crate::state::{EntityState, Occupants};

/// What a snapshot is made from.
#[derive(Clone, Copy, Debug)]
pub struct View<'a> {
    /// The world.
    pub world: &'a World,
    /// Its seats, refreshed this tick.
    pub occupants: &'a Occupants,
    /// The entities the client sees, most important first.
    pub entities: &'a [EntityId],
    /// The client's handles. An entity gets one when its spawn is announced.
    pub handles: &'a HandleTable,
}

/// One record that was sent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sent {
    /// The entity.
    pub entity: EntityId,
    /// Its name on the wire.
    pub handle: EntityHandle,
    /// The state the client will hold, which quantization makes differ from the world's. A later
    /// snapshot must be encoded against this one, or the two ends drift apart.
    pub state: EntityState,
}

/// What one snapshot cost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnapshotStats {
    /// Datagrams sent.
    pub datagrams: usize,
    /// Their payload in bytes.
    pub bytes: usize,
    /// Records written.
    pub records: usize,
    /// Of those, the ones written in full: their entity is not in the baseline. The others are
    /// deltas.
    pub full: usize,
    /// Bits of those records, without headers and padding.
    pub record_bits: u32,
    /// Entities left out because they are gone or were not announced to the client: one handle
    /// it does not know would make it drop the rest of the datagram.
    pub unknown: usize,
    /// Entities left out because the snapshot was long enough without them.
    pub over_budget: usize,
    /// Entities left out because they are outside the coordinates the wire can carry
    /// (networking.md, open question 11).
    pub out_of_range: usize,
}

/// Builds the snapshots of one client. It allocates when created, not after.
#[derive(Debug)]
pub struct SnapshotBuilder {
    payload: usize,
    scratch: Box<[u8; MAX_DATAGRAM_PAYLOAD]>,
    next: SnapshotSeq,
    sent: Vec<Sent>,
}

impl SnapshotBuilder {
    /// A builder whose first snapshot has sequence 0.
    pub fn new(config: &SnapshotConfig) -> Self {
        Self {
            payload: config.payload(),
            scratch: Box::new([0; MAX_DATAGRAM_PAYLOAD]),
            next: SnapshotSeq::default(),
            sent: Vec::with_capacity(config.records()),
        }
    }

    /// The header of the next snapshot, encoded against `baseline` or in full without one.
    pub fn begin(&mut self, tick: Tick, baseline: Option<SnapshotSeq>) -> SnapshotHeader {
        let seq = self.next;
        self.next = seq.next();
        SnapshotHeader {
            tick,
            seq,
            baseline,
            part: 0,
            is_last: false,
        }
    }

    /// Writes the snapshot `header` starts and passes each datagram to `send`.
    ///
    /// `baseline` gives the state of an entity of a kind in the snapshot the header names, `None`
    /// when it was not in there. Every datagram carries the header, so losing one loses only its
    /// own records; each says which part it is and whether it is the last. An unchanged entity still
    /// has a record, of 24 bits; a client that sees nobody
    /// still gets the header.
    ///
    /// All of them together have at most `room` bytes, or 64 if that is less: any record fits in
    /// those. The entities at the end, which matter least, are left out for it.
    pub fn write_datagrams(
        &mut self,
        header: &SnapshotHeader,
        view: &View<'_>,
        room: usize,
        baseline: impl Fn(EntityHandle, EntityKind) -> Option<EntityState>,
        mut send: impl FnMut(&[u8]),
    ) -> Result<SnapshotStats> {
        self.sent.clear();
        let mut stats = SnapshotStats::default();
        let mut waiting = view
            .entities
            .iter()
            .filter_map(|&entity| {
                let state = EntityState::read(view.world, view.occupants, view.handles, entity);
                let Some((handle, state)) = view.handles.lookup(entity).zip(state) else {
                    stats.unknown += 1;
                    return None;
                };
                if !in_range(&state) {
                    stats.out_of_range += 1;
                    return None;
                }
                Some((entity, handle, state))
            })
            .peekable();

        let (mut datagrams, mut bytes, mut full, mut record_bits) = (0, 0, 0, 0);
        for part in 0..=SnapshotHeader::MAX_PART {
            // Shorter only where the budget ends: a record fits, or is not begun.
            let payload = self.payload.min(room.saturating_sub(bytes));
            let payload = payload.max(MIN_DATAGRAM_PAYLOAD);
            let header = SnapshotHeader { part, ..*header };
            let mut out = SnapshotEncoder::new(&mut self.scratch[..payload], &header)?;
            let free = out.free_bits();
            while let Some((entity, handle, now)) = waiting.peek() {
                let (entity, handle) = (*entity, *handle);
                let kind = match now {
                    EntityState::Ped(_) => EntityKind::Ped,
                    EntityState::Vehicle(_) => EntityKind::Vehicle,
                };
                let base = baseline(handle, kind);
                let Some(state) = write_record(&mut out, handle, now, base.as_ref())? else {
                    break;
                };
                full += usize::from(base.is_none());
                self.sent.push(Sent {
                    entity,
                    handle,
                    state,
                });
                waiting.next();
            }
            record_bits += free - out.free_bits();
            let length = payload - out.free_bits() as usize / 8;
            let is_last = part == SnapshotHeader::MAX_PART
                || waiting.peek().is_none()
                || room.saturating_sub(bytes + length) < MIN_DATAGRAM_PAYLOAD;
            if is_last {
                out.set_last();
            }
            let datagram = out.finish()?;
            datagrams += 1;
            bytes += datagram.len();
            send(datagram);
            if is_last {
                break;
            }
        }
        let over_budget = waiting.count();
        Ok(SnapshotStats {
            datagrams,
            bytes,
            records: self.sent.len(),
            full,
            record_bits,
            over_budget,
            ..stats
        })
    }

    /// The records of the last snapshot, for [`BaselineRing::push`](crate::BaselineRing::push).
    pub fn sent(&self) -> &[Sent] {
        &self.sent
    }
}

/// `None` when the record does not fit what is left of the datagram.
fn write_record(
    out: &mut SnapshotEncoder<'_>,
    handle: EntityHandle,
    now: &EntityState,
    base: Option<&EntityState>,
) -> Result<Option<EntityState>> {
    Ok(match (now, base) {
        (EntityState::Ped(now), Some(EntityState::Ped(base))) => out
            .write_ped(handle, now, Some(base))?
            .map(EntityState::Ped),
        (EntityState::Ped(now), _) => out.write_ped(handle, now, None)?.map(EntityState::Ped),
        (EntityState::Vehicle(now), Some(EntityState::Vehicle(base))) => out
            .write_vehicle(handle, now, Some(base))?
            .map(EntityState::Vehicle),
        (EntityState::Vehicle(now), _) => out
            .write_vehicle(handle, now, None)?
            .map(EntityState::Vehicle),
    })
}

fn in_range(state: &EntityState) -> bool {
    is_encodable(match state {
        EntityState::Ped(ped) => ped.position,
        EntityState::Vehicle(vehicle) => vehicle.position,
    })
}

/// The codec would clamp a position beyond its range to a place the entity is not at.
pub(crate) fn is_encodable(position: [f32; 3]) -> bool {
    position
        .iter()
        .all(|axis| axis.abs() < CoordCodec::ABSOLUTE.range)
}
