//! A world seen by one client, shared by the tests and the bench.
#![allow(dead_code, reason = "each of them uses a part of it")]

use sixm_common::{EntityId, Tick};
use sixm_proto::{AckWindow, EntityHandle, HandleTable, SnapshotSeq, VehicleFlags};
use sixm_sync::{
    BaselineRing, EntityState, Occupants, SnapshotBuilder, SnapshotConfig, SnapshotStats, View,
};
use sixm_world::{EntityKind, MovementState, StateClaim, World};

/// What the server keeps for one client.
pub struct Client {
    pub builder: SnapshotBuilder,
    pub ring: BaselineRing,
    /// The sequence of the last snapshot.
    pub last: SnapshotSeq,
}

impl Client {
    pub fn new(config: &SnapshotConfig) -> Self {
        Self {
            builder: SnapshotBuilder::new(config),
            ring: BaselineRing::new(config),
            last: SnapshotSeq::default(),
        }
    }

    /// Sends a snapshot against the newest acked one.
    pub fn snapshot(
        &mut self,
        tick: Tick,
        view: &View<'_>,
        send: impl FnMut(&[u8]),
    ) -> SnapshotStats {
        self.snapshot_within(usize::MAX, tick, view, send)
    }

    /// The same, in at most `room` bytes.
    pub fn snapshot_within(
        &mut self,
        room: usize,
        tick: Tick,
        view: &View<'_>,
        send: impl FnMut(&[u8]),
    ) -> SnapshotStats {
        let header = self.builder.begin(tick, self.ring.newest_acked());
        self.last = header.seq;
        let baseline = header.baseline.and_then(|seq| self.ring.baseline(seq));
        let stats = self
            .builder
            .write_datagrams(
                &header,
                view,
                room,
                |handle, kind| baseline?.state(handle, kind),
                send,
            )
            .expect("snapshot");
        self.ring.push(header.seq, self.builder.sent());
        stats
    }

    /// The client applied `seq`.
    pub fn ack(&mut self, seq: SnapshotSeq) {
        let mut window = AckWindow::default();
        window.record(seq);
        self.ring.ack(window);
    }
}

pub struct Scene {
    pub world: World,
    pub occupants: Occupants,
    pub handles: HandleTable,
    pub entities: Vec<EntityId>,
    pub client: Client,
}

impl Scene {
    /// `peds` then `vehicles`, all standing still and never sent.
    pub fn new(peds: usize, vehicles: usize) -> Self {
        let mut world = World::new();
        let mut handles = HandleTable::new();
        let kinds = std::iter::repeat_n(EntityKind::Ped, peds)
            .chain(std::iter::repeat_n(EntityKind::Vehicle, vehicles));
        let entities: Vec<_> = kinds
            .enumerate()
            .map(|(index, kind)| {
                let position = [index as f32 * 3.0, -50.0, 20.0];
                let entity = world.spawn(kind, 1, position, 0.0, 0).expect("room");
                handles.handle_for(entity).expect("handle");
                entity
            })
            .collect();
        Self {
            world,
            occupants: Occupants::default(),
            handles,
            entities,
            client: Client::new(&SnapshotConfig::default()),
        }
    }

    /// The same, once the client acked a first snapshot of it.
    pub fn acked(peds: usize, vehicles: usize) -> Self {
        let mut scene = Self::new(peds, vehicles);
        scene.snapshot(|_| {});
        scene.ack();
        scene
    }

    /// Changes every field a moving entity changes.
    pub fn move_all(&mut self, step: u32) {
        // Back and forth, within the range of a relative position.
        let phase = (step % 8) as f32;
        for &entity in &self.entities {
            let mut position = self.world.position(entity).expect("live");
            position[1] = -50.0 + phase;
            let ped = self.world.kind(entity) == Some(EntityKind::Ped);
            let claim = StateClaim {
                position: Some(position),
                rotation: Some([phase * 0.1, 0.0, 0.0]),
                velocity: Some([phase, 1.0, 0.0]),
                speed: Some(phase * 0.5),
                movement: Some(if step.is_multiple_of(2) {
                    MovementState::Run
                } else {
                    MovementState::Sprint
                }),
                health: None,
                flags: (!ped).then(|| {
                    let flags = if step.is_multiple_of(2) {
                        VehicleFlags::ENGINE_ON
                    } else {
                        VehicleFlags::ROLLING
                    };
                    flags.wire()
                }),
            };
            self.world.apply(entity, &claim, Tick(step)).expect("live");
        }
    }

    /// Sends a snapshot against the newest acked one.
    pub fn snapshot(&mut self, send: impl FnMut(&[u8])) -> SnapshotStats {
        self.snapshot_within(usize::MAX, send)
    }

    /// The same, in at most `room` bytes.
    pub fn snapshot_within(&mut self, room: usize, send: impl FnMut(&[u8])) -> SnapshotStats {
        self.occupants.refresh(&self.world);
        let view = View {
            world: &self.world,
            occupants: &self.occupants,
            entities: &self.entities,
            handles: &self.handles,
        };
        self.client.snapshot_within(room, Tick(1), &view, send)
    }

    /// Makes the last snapshot the baseline.
    pub fn ack(&mut self) {
        self.client.ack(self.client.last);
    }

    /// The state of `entity` the next snapshot is encoded against.
    pub fn acked_state(&self, entity: EntityId) -> Option<EntityState> {
        let handle: EntityHandle = self.handles.lookup(entity)?;
        let ring = &self.client.ring;
        let snapshot = ring.baseline(ring.newest_acked()?)?;
        snapshot.state(handle, self.world.kind(entity)?)
    }
}
