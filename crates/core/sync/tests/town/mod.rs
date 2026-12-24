//! Three players around a parked car.

use sixm_common::{ClientId, EntityId, SessionId, Tick};
use sixm_proto::HandleTable;
use sixm_proto::control::{Seat, TakebackReason};
use sixm_sync::{
    Notice, Occupants, OwnershipConfig, OwnershipTable, SnapshotBuilder, SnapshotConfig, States,
    View, spawn_ped,
};
use sixm_world::{EntityKind, PlayerRecord, StateClaim, World};

pub const ANA: ClientId = ClientId(1);
pub const BEN: ClientId = ClientId(2);
pub const CLEO: ClientId = ClientId(3);

/// Made up: two doors a metre to each side.
pub const SEATS: [[f32; 3]; 4] = [
    [-1.0, 0.0, 0.0],
    [1.0, 0.0, 0.0],
    [-1.0, -1.0, 0.0],
    [1.0, -1.0, 0.0],
];

pub struct Town {
    pub world: World,
    pub table: OwnershipTable,
    pub players: [PlayerRecord; 3],
    pub car: EntityId,
    pub now: Tick,
    pub notices: Vec<Notice>,
}

/// Where a player starts: near the car, which is at the origin.
pub fn at(client: ClientId) -> [f32; 3] {
    [-1.5, f32::from(client.0) * 0.5, 0.0]
}

#[allow(dead_code, reason = "the allocation test needs only some of it")]
impl Town {
    pub fn new() -> Self {
        let mut world = World::new();
        let players = [ANA, BEN, CLEO].map(|client| {
            let session = SessionId(u32::from(client.0) * 10);
            let mut record = PlayerRecord::new(client, session, at(client));
            spawn_ped(&mut world, &mut record, 1).expect("room");
            record
        });
        let car = world
            .spawn(EntityKind::Vehicle, 2, [0.0; 3], 0.0, 0)
            .expect("room");
        Self {
            world,
            table: OwnershipTable::new(OwnershipConfig {
                seat_offsets: SEATS,
                ..OwnershipConfig::default()
            }),
            players,
            car,
            now: Tick(0),
            notices: Vec::with_capacity(16),
        }
    }

    pub fn ped(&self, client: ClientId) -> EntityId {
        self.players[usize::from(client.0) - 1].ped.expect("a ped")
    }

    pub fn request(&mut self, client: ClientId, seat: Seat) {
        self.table
            .request_seat(client, self.car, seat, &mut self.notices);
    }

    /// One tick in which every client that owns something sends it.
    pub fn tick(&mut self) {
        self.ticks(1, &[ANA, BEN, CLEO]);
    }

    /// `count` ticks in which only `heard` send updates.
    pub fn ticks(&mut self, count: u32, heard: &[ClientId]) {
        for _ in 0..count {
            self.now += 1;
            for &client in heard {
                for entity in [self.ped(client), self.car] {
                    if sixm_sync::simulator(&self.world, entity) == Some(client) {
                        let position = self.world.position(entity).expect("live");
                        self.update(client, entity, position);
                    }
                }
            }
            self.table
                .tick(&mut self.world, self.now, &mut self.notices);
        }
    }

    /// An update as the server handles it; whether it was accepted.
    pub fn update(&mut self, client: ClientId, entity: EntityId, position: [f32; 3]) -> bool {
        let claim = StateClaim {
            position: Some(position),
            ..StateClaim::default()
        };
        let accepted = self
            .table
            .accept_update(&mut self.world, entity, client, &claim);
        if accepted {
            self.world.apply(entity, &claim, self.now).expect("live");
        }
        accepted
    }

    /// Puts `client` at the wheel.
    pub fn drive(&mut self, client: ClientId) {
        self.request(client, Seat::Driver);
        self.tick();
        self.tick();
        assert_eq!(sixm_sync::simulator(&self.world, self.car), Some(client));
    }

    pub fn freeze(&mut self, entity: EntityId, reason: TakebackReason) {
        self.table
            .freeze(&mut self.world, entity, reason, self.now, &mut self.notices);
    }

    pub fn place(&mut self, client: ClientId, position: [f32; 3]) {
        assert!(self.update(client, self.ped(client), position));
    }

    pub fn car_in_bucket(&mut self, bucket: u16) -> EntityId {
        self.world
            .spawn(EntityKind::Vehicle, 2, [0.0; 3], 0.0, bucket)
            .expect("room")
    }

    /// Its owner moves the car.
    pub fn turn_car(&mut self, position: [f32; 3], yaw: f32) {
        let claim = StateClaim {
            position: Some(position),
            rotation: Some([yaw, 0.0, 0.0]),
            ..StateClaim::default()
        };
        self.world.apply(self.car, &claim, self.now).expect("live");
    }

    /// Builds the snapshot of a client whose every datagram is lost.
    pub fn snapshot_to_nowhere(&mut self) {
        let mut builder = SnapshotBuilder::new(&SnapshotConfig::default());
        let mut occupants = Occupants::default();
        occupants.refresh(&self.world);
        let mut states = States::default();
        states.refresh(&self.world);
        let entities: Vec<_> = self.world.entities().map(|entity| (entity, None)).collect();
        let header = builder.begin(self.now, None);
        let view = View {
            states: &states,
            occupants: &occupants,
            entities: &entities,
            handles: &HandleTable::new(),
        };
        builder
            .write_datagrams(&header, &view, usize::MAX, None, |_lost| {})
            .expect("a snapshot");
    }
}
