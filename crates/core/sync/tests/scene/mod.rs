//! A world seen by one client, shared by the tests and the bench.

use sixm_common::{EntityId, Tick};
use sixm_proto::{HandleTable, SnapshotSeq, VehicleFlags};
use sixm_sync::{EntityState, Occupants, SnapshotBuilder, SnapshotConfig, SnapshotStats, View};
use sixm_world::{EntityKind, MovementState, StateClaim, World};

pub struct Scene {
    pub world: World,
    pub occupants: Occupants,
    pub handles: HandleTable,
    pub entities: Vec<EntityId>,
    pub builder: SnapshotBuilder,
    /// The last snapshot, by entity slot.
    pub baseline: Vec<Option<EntityState>>,
    pub seq: Option<SnapshotSeq>,
    /// The sequence of the last snapshot.
    pub last: SnapshotSeq,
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
            baseline: vec![None; entities.len()],
            entities,
            builder: SnapshotBuilder::new(&SnapshotConfig::default()),
            seq: None,
            last: SnapshotSeq::default(),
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

    /// Sends a snapshot against the acked one.
    pub fn snapshot(&mut self, send: impl FnMut(&[u8])) -> SnapshotStats {
        self.occupants.refresh(&self.world);
        let header = self.builder.begin(Tick(1), self.seq);
        self.last = header.seq;
        let view = View {
            world: &self.world,
            occupants: &self.occupants,
            entities: &self.entities,
            handles: &self.handles,
        };
        let baseline = &self.baseline;
        self.builder
            .write_datagrams(
                &header,
                &view,
                |entity| baseline.get(entity.index() as usize)?.as_ref(),
                send,
            )
            .expect("snapshot")
    }

    /// Makes the last snapshot the baseline.
    pub fn ack(&mut self) {
        for sent in self.builder.sent() {
            self.baseline[sent.entity.index() as usize] = Some(sent.state);
        }
        self.seq = Some(self.last);
    }
}
