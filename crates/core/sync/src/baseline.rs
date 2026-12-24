//! What a client holds: the last snapshots sent to it, and which of them it acked
//! (networking.md §6).
//!
//! Entries hold the codes of the wire instead of the values they decode to. That is exact, since
//! the client only ever holds decoded values, and it is what keeps a ring at 61 KB.

use std::cell::Cell;

use sixm_proto::control::Seat;
use sixm_proto::{
    AckWindow, AngleCodec, EntityHandle, MovementState, Occupancy, PedFlags, PedState, SEAT_COUNT,
    SnapshotParts, SnapshotSeq, SpeedCodec, VehicleFlags, VehicleState, VelocityCodec,
};

use sixm_world::EntityKind;

use crate::config::SnapshotConfig;
use crate::snapshot::Sent;
use crate::state::EntityState;

/// The last snapshots sent to one client. It allocates when created, not after.
///
/// An ack must mean that the client applied every datagram of a snapshot: the ring cannot tell
/// which records were in one that got lost. [`add`](Self::add) says when that is so.
#[derive(Debug)]
pub struct BaselineRing {
    snapshots: Box<[Snapshot]>,
    /// Where the next snapshot goes, which is where the oldest one is.
    next: usize,
    /// The datagrams a client has of each snapshot, by its place in the ring. Empty on a server,
    /// which [`push`](Self::push)es whole ones.
    parts: Vec<SnapshotParts>,
}

impl BaselineRing {
    /// A ring that holds nothing yet.
    pub fn new(config: &SnapshotConfig) -> Self {
        let empty = || Snapshot {
            seq: None,
            acked: false,
            peds: Vec::with_capacity(config.n_ped),
            vehicles: Vec::with_capacity(config.n_vehicle),
            next_ped: Cell::new(0),
            next_vehicle: Cell::new(0),
        };
        Self {
            snapshots: std::iter::repeat_with(empty)
                .take(config.ring_depth())
                .collect(),
            next: 0,
            parts: Vec::new(),
        }
    }

    /// Keeps the snapshot `seq`, in place of the oldest one.
    ///
    /// Records beyond the configured number of entities are not kept, which bounds the memory;
    /// those entities are written in full again.
    pub fn push(&mut self, seq: SnapshotSeq, sent: &[Sent]) {
        let depth = self.snapshots.len();
        if let Some(parts) = self.parts.get_mut(self.next) {
            *parts = SnapshotParts::default();
        }
        let snapshot = &mut self.snapshots[self.next];
        self.next = (self.next + 1) % depth;
        snapshot.seq = Some(seq);
        snapshot.acked = false;
        snapshot.peds.clear();
        snapshot.vehicles.clear();
        snapshot.add(sent);
    }

    /// Keeps the records of one datagram of the snapshot `seq`, which a client receives in several,
    /// starting it as [`push`](Self::push) does. `true` once all of them are in: only then may the
    /// client ack it.
    pub fn add(&mut self, seq: SnapshotSeq, sent: &[Sent], part: u8, is_last: bool) -> bool {
        // Once, with the first datagram a client gets.
        self.parts
            .resize(self.snapshots.len(), SnapshotParts::default());
        let held = |snapshot: &Snapshot| snapshot.seq == Some(seq);
        let index = match self.snapshots.iter().position(held) {
            Some(index) => index,
            None => {
                let index = self.next;
                self.push(seq, &[]);
                index
            }
        };
        let parts = &mut self.parts[index];
        // A datagram that comes twice would fill the room of the ones still on their way.
        if !parts.has(part) {
            self.snapshots[index].add(sent);
        }
        parts.add(part, is_last)
    }

    /// Marks the snapshots of `window` as held by the client. Those that already left the ring,
    /// or were never sent, are ignored.
    pub fn ack(&mut self, window: AckWindow) {
        for snapshot in &mut self.snapshots {
            snapshot.acked |= snapshot.seq.is_some_and(|seq| window.contains(seq));
        }
    }

    /// The baseline of the next snapshot: the newest one the client acked. `None` when all of
    /// those left the ring, and then the next snapshot has to be full.
    pub fn newest_acked(&self) -> Option<SnapshotSeq> {
        let (newer, older) = self.snapshots.split_at(self.next);
        newer
            .iter()
            .rev()
            .chain(older.iter().rev())
            .find(|snapshot| snapshot.acked)?
            .seq
    }

    /// The snapshot `seq`, `None` when it is not in the ring.
    pub fn baseline(&self, seq: SnapshotSeq) -> Option<&Snapshot> {
        self.snapshots
            .iter()
            .find(|snapshot| snapshot.seq == Some(seq))
    }

    /// Forgets an entity the client was told to remove, so that its handle can be given to
    /// another one.
    pub fn remove(&mut self, handle: EntityHandle) {
        for snapshot in &mut self.snapshots {
            snapshot.peds.retain(|ped| ped.handle != handle);
            snapshot.vehicles.retain(|vehicle| vehicle.handle != handle);
        }
    }

    /// Bytes this ring takes, whatever it holds.
    pub fn memory(&self) -> usize {
        let entries = |snapshot: &Snapshot| {
            snapshot.peds.capacity() * size_of::<Ped>()
                + snapshot.vehicles.capacity() * size_of::<Vehicle>()
        };
        size_of_val(&*self.snapshots)
            + self.parts.capacity() * size_of::<SnapshotParts>()
            + self.snapshots.iter().map(entries).sum::<usize>()
    }
}

/// `entries` never grows past what it was created with.
fn push_within<T>(entries: &mut Vec<T>, entry: T) {
    if entries.len() < entries.capacity() {
        entries.push(entry);
    }
}

/// One snapshot of a [`BaselineRing`].
#[derive(Debug)]
pub struct Snapshot {
    seq: Option<SnapshotSeq>,
    acked: bool,
    peds: Vec<Ped>,
    vehicles: Vec<Vehicle>,
    /// Where the next look for a record of each kind starts: after the one found last.
    next_ped: Cell<u16>,
    next_vehicle: Cell<u16>,
}

impl Snapshot {
    fn add(&mut self, sent: &[Sent]) {
        for Sent { handle, state, .. } in sent {
            match state {
                EntityState::Ped(ped) => push_within(&mut self.peds, Ped::pack(*handle, ped)),
                EntityState::Vehicle(vehicle) => {
                    push_within(&mut self.vehicles, Vehicle::pack(*handle, vehicle));
                }
            }
        }
    }

    /// The state of an entity, `None` when the snapshot had no record of it.
    pub fn state(&self, handle: EntityHandle, kind: EntityKind) -> Option<EntityState> {
        match kind {
            EntityKind::Ped => find_from(&self.peds, &self.next_ped, |ped| ped.handle == handle)
                .map(|ped| EntityState::Ped(ped.unpack())),
            EntityKind::Vehicle => find_from(&self.vehicles, &self.next_vehicle, |vehicle| {
                vehicle.handle == handle
            })
            .map(|vehicle| EntityState::Vehicle(vehicle.unpack())),
        }
    }
}

/// The entry `is_it` accepts, looked for from `next` on and then before it. The entities of a
/// snapshot keep their order from one to the next, so the one asked for is usually the first
/// looked at. From the start every time, one snapshot costs the square of its records.
fn find_from<'a, T>(
    entries: &'a [T],
    next: &Cell<u16>,
    is_it: impl Fn(&T) -> bool,
) -> Option<&'a T> {
    let (before, from) = entries.split_at(usize::from(next.get()).min(entries.len()));
    let index = match from.iter().position(&is_it) {
        Some(index) => before.len() + index,
        None => before.iter().position(&is_it)?,
    };
    next.set((index + 1) as u16);
    entries.get(index)
}

/// A [`PedState`] in 20 bytes.
#[derive(Clone, Copy, Debug)]
struct Ped {
    position: [f32; 3],
    handle: EntityHandle,
    yaw: u16,
    movement: MovementState,
    speed: u8,
    health: u8,
    flags: PedFlags,
}

impl Ped {
    fn pack(handle: EntityHandle, state: &PedState) -> Self {
        Self {
            position: state.position,
            handle,
            yaw: AngleCodec::PED_YAW.encode(state.yaw) as u16,
            movement: state.movement,
            speed: SpeedCodec::encode(state.speed),
            health: state.health,
            flags: state.flags,
        }
    }

    fn unpack(&self) -> PedState {
        PedState {
            position: self.position,
            yaw: AngleCodec::PED_YAW.decode(u32::from(self.yaw)),
            movement: self.movement,
            speed: SpeedCodec::decode(self.speed),
            health: self.health,
            flags: self.flags,
        }
    }
}

const SEATS: [Seat; SEAT_COUNT] = [
    Seat::Driver,
    Seat::FrontRight,
    Seat::RearLeft,
    Seat::RearRight,
];

/// A [`VehicleState`] in 36 bytes.
#[derive(Clone, Copy, Debug)]
struct Vehicle {
    position: [f32; 3],
    handle: EntityHandle,
    rotation: [u16; 3],
    velocity: [i16; 3],
    /// Meaningful for the seats of `taken`.
    occupants: [EntityHandle; SEAT_COUNT],
    /// Bit `i` is seat `i`.
    taken: u8,
    flags: VehicleFlags,
}

impl Vehicle {
    fn pack(handle: EntityHandle, state: &VehicleState) -> Self {
        let mut taken = 0;
        let occupants = SEATS.map(|seat| match state.occupancy.get(seat) {
            Some(occupant) => {
                taken |= 1 << seat as u8;
                occupant
            }
            None => EntityHandle::from_bits(0),
        });
        Self {
            position: state.position,
            handle,
            rotation: state
                .rotation
                .map(|angle| AngleCodec::VEHICLE.encode(angle) as u16),
            velocity: state
                .velocity
                .map(|axis| VelocityCodec::VEHICLE.encode(axis) as i16),
            occupants,
            taken,
            flags: state.flags,
        }
    }

    fn unpack(&self) -> VehicleState {
        let occupancy = SEATS
            .into_iter()
            .zip(self.occupants)
            .filter(|(seat, _)| self.taken & (1 << *seat as u8) != 0)
            .fold(Occupancy::EMPTY, |occupancy, (seat, occupant)| {
                occupancy.with(seat, occupant)
            });
        VehicleState {
            position: self.position,
            rotation: self
                .rotation
                .map(|code| AngleCodec::VEHICLE.decode(u32::from(code))),
            velocity: self
                .velocity
                .map(|code| VelocityCodec::VEHICLE.decode(i32::from(code))),
            flags: self.flags,
            occupancy,
        }
    }
}
