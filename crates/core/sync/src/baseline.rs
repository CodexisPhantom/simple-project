//! What a client holds: the last snapshots sent to it, and which of them it acked
//! (networking.md §6).
//!
//! Entries hold the codes of the wire instead of the values they decode to. That is exact, since
//! the client only ever holds decoded values, and it is what keeps a ring at 61 KB.

use std::cell::Cell;

use sixm_proto::{
    AckWindow, EntityHandle, MovementState, PedCodes, PedFlags, SEAT_COUNT, SnapshotParts,
    SnapshotSeq, VehicleCodes, VehicleFlags,
};

use sixm_world::EntityKind;

use crate::config::SnapshotConfig;
use crate::snapshot::{Sent, SnapshotBuilder};
use crate::state::{Codes, EntityState};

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
        self.start(seq).add(sent);
    }

    /// Keeps what `builder` just wrote as the snapshot `seq`, like [`push`](Self::push) without
    /// packing the states a second time.
    pub fn keep(&mut self, seq: SnapshotSeq, builder: &SnapshotBuilder) {
        let snapshot = self.start(seq);
        for (_, handle, codes) in builder.records() {
            snapshot.add_codes(*handle, codes);
        }
    }

    /// The snapshot `seq` with no records yet, in place of the oldest one.
    fn start(&mut self, seq: SnapshotSeq) -> &mut Snapshot {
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
        snapshot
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
        self.acked().next()
    }

    /// The baseline of the snapshot `next` of a client that is sent some entities with every
    /// `every`th one only: the newest it acked a multiple of `every` back, which holds those that
    /// `next` does. Without one, the newest it acked.
    pub fn newest_acked_like(&self, next: SnapshotSeq, every: u16) -> Option<SnapshotSeq> {
        let alike = self.acked().find(|&seq| is_alike(seq, next, every));
        alike.or_else(|| self.newest_acked())
    }

    fn newest_first(&self) -> impl Iterator<Item = &Snapshot> {
        let (newer, older) = self.snapshots.split_at(self.next);
        newer.iter().rev().chain(older.iter().rev())
    }

    /// The acked snapshots, newest first.
    fn acked(&self) -> impl Iterator<Item = SnapshotSeq> + '_ {
        self.newest_first()
            .filter(|snapshot| snapshot.acked)
            .filter_map(|snapshot| snapshot.seq)
    }

    /// Whether a record of `handle` for the snapshot `next` is worth sending out of its turn: its
    /// baseline holds the entity, or no snapshot like `next` is on its way with it, because a
    /// second record in full would say nothing new before the first is acked. One that is older
    /// than the newest ack is not on its way any more: it got lost. Without a baseline everything is
    /// written in full anyway, so that a client that has acked nothing yet misses nobody.
    pub(crate) fn is_ready(
        &self,
        handle: EntityHandle,
        state: &Codes,
        next: SnapshotSeq,
        baseline: Option<&Snapshot>,
        every: u16,
    ) -> bool {
        let Some(baseline) = baseline else {
            return true;
        };
        let on_the_way = self.newest_first().take_while(|snapshot| !snapshot.acked);
        baseline.holds(handle, state)
            || !on_the_way
                .filter(|snapshot| snapshot.seq.is_some_and(|seq| is_alike(seq, next, every)))
                .any(|snapshot| snapshot.holds(handle, state))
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

/// Whether `seq` is a multiple of `every` snapshots before `next`.
fn is_alike(seq: SnapshotSeq, next: SnapshotSeq, every: u16) -> bool {
    next.0.wrapping_sub(seq.0).is_multiple_of(every.max(1))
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
            let codes = match state {
                EntityState::Ped(ped) => Codes::Ped(PedCodes::of(ped)),
                EntityState::Vehicle(vehicle) => Codes::Vehicle(VehicleCodes::of(vehicle)),
            };
            self.add_codes(*handle, &codes);
        }
    }

    fn add_codes(&mut self, handle: EntityHandle, codes: &Codes) {
        match codes {
            Codes::Ped(ped) => push_within(&mut self.peds, Ped::new(handle, ped)),
            Codes::Vehicle(vehicle) => {
                push_within(&mut self.vehicles, Vehicle::new(handle, vehicle));
            }
        }
    }

    /// The state of an entity, `None` when the snapshot had no record of it.
    pub fn state(&self, handle: EntityHandle, kind: EntityKind) -> Option<EntityState> {
        let codes = match kind {
            EntityKind::Ped => Codes::Ped(self.ped(handle)?),
            EntityKind::Vehicle => Codes::Vehicle(self.vehicle(handle)?),
        };
        Some(codes.state())
    }

    /// Whether it has a record of `handle`, of the kind `state` is.
    fn holds(&self, handle: EntityHandle, state: &Codes) -> bool {
        match state {
            Codes::Ped(_) => self.ped(handle).is_some(),
            Codes::Vehicle(_) => self.vehicle(handle).is_some(),
        }
    }

    pub(crate) fn ped(&self, handle: EntityHandle) -> Option<PedCodes> {
        find_from(&self.peds, &self.next_ped, |ped| ped.handle == handle).map(Ped::codes)
    }

    pub(crate) fn vehicle(&self, handle: EntityHandle) -> Option<VehicleCodes> {
        let is_it = |vehicle: &Vehicle| vehicle.handle == handle;
        find_from(&self.vehicles, &self.next_vehicle, is_it).map(Vehicle::codes)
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

/// A [`PedState`](sixm_proto::PedState) in 20 bytes.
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
    fn new(handle: EntityHandle, codes: &PedCodes) -> Self {
        Self {
            position: codes.position,
            handle,
            yaw: codes.yaw,
            movement: codes.movement,
            speed: codes.speed,
            health: codes.health,
            flags: codes.flags,
        }
    }

    fn codes(&self) -> PedCodes {
        PedCodes {
            position: self.position,
            yaw: self.yaw,
            movement: self.movement,
            speed: self.speed,
            health: self.health,
            flags: self.flags,
        }
    }
}

/// A [`VehicleState`](sixm_proto::VehicleState) in 36 bytes.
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
    fn new(handle: EntityHandle, codes: &VehicleCodes) -> Self {
        Self {
            position: codes.position,
            handle,
            rotation: codes.rotation,
            velocity: codes.velocity,
            occupants: codes.occupants,
            taken: codes.taken,
            flags: codes.flags,
        }
    }

    fn codes(&self) -> VehicleCodes {
        VehicleCodes {
            position: self.position,
            rotation: self.rotation,
            velocity: self.velocity,
            flags: self.flags,
            occupants: self.occupants,
            taken: self.taken,
        }
    }
}
