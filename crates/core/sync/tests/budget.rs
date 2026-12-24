//! A client that sees more than its budget pays for: what is near stays, and nothing is broken.

mod scene;

use scene::Scene;
use sixm_common::{ClientId, EntityId, SessionId, Tick};
use sixm_proto::control::ControlMessage;
use sixm_sync::{
    CreateConfig, Creator, ModelList, Outflow, Players, PlayersConfig, Replica, SnapshotConfig,
};
use sixm_telemetry::metrics::Registry;
use sixm_world::{EntityKind, StateClaim, WorldTick};

/// A server with one player, among peds that all walk.
struct Crowd {
    world: WorldTick,
    players: Players,
    client: ClientId,
    /// The nearest first.
    peds: Vec<EntityId>,
    replica: Replica,
    now: Tick,
}

impl Crowd {
    fn new(peds: usize, budget_bytes_per_s: u32) -> Self {
        let registry = Registry::new();
        let counter = |name| registry.counter(name).expect("new registry");
        let (denied, spawned) = (counter("denied"), counter("spawned"));
        let models = ModelList::default();
        let creator = Creator::new(CreateConfig::default(), models, denied, spawned);
        let mut config = PlayersConfig {
            budget_bytes_per_s,
            ..PlayersConfig::default()
        };
        // What a budget leaves out is about distance, which a lower rate for those far would hide.
        config.interest.far_every = 1;
        let mut players = Players::new(config, creator, counter("rejects"));
        let mut world = WorldTick::default();
        let store = world.world_mut();
        let client = players
            .join(store, SessionId(1), None, "ana", Tick(0))
            .expect("room");
        let peds = (1..=peds)
            .map(|index| {
                let position = [index as f32, 0.0, 0.0];
                store
                    .spawn(EntityKind::Ped, 1, position, 0.0, 0)
                    .expect("room")
            })
            .collect();
        Self {
            world,
            players,
            client,
            peds,
            replica: Replica::new(&SnapshotConfig::default()),
            now: Tick(0),
        }
    }

    /// One tick, in which everyone moves. Gives what it came to, and the bytes sent.
    fn tick(&mut self) -> (Outflow, usize) {
        self.now += 1;
        let now = self.now;
        self.world.advance(now, []);
        for (index, &ped) in self.peds.iter().enumerate() {
            let y = (now.0 % 16) as f32 * 0.1;
            let claim = StateClaim {
                position: Some([(index + 1) as f32, y, 0.0]),
                speed: Some(y),
                ..StateClaim::default()
            };
            self.world
                .world_mut()
                .apply(ped, &claim, now)
                .expect("live");
        }
        self.players.tick(self.world.world_mut(), now);
        for notice in self.players.notices() {
            match notice.message {
                ControlMessage::EntitySpawned {
                    entity,
                    kind,
                    model,
                } => {
                    let entity = EntityId::from_bits(entity);
                    self.replica.spawned(entity, kind, model).expect("room");
                }
                ControlMessage::EntityExit { entity } => {
                    self.replica
                        .exited(EntityId::from_bits(entity))
                        .expect("known");
                }
                _ => {}
            }
        }
        let (client, replica, mut bytes) = (self.client, &mut self.replica, 0);
        let outflow = self.players.send(self.world.world(), now, |to, datagram| {
            assert_eq!(to, client);
            bytes += datagram.len();
            replica.receive(datagram).expect("readable");
        });
        (outflow, bytes)
    }

    /// In which tick the client last heard of each ped.
    fn heard(&self) -> Vec<Option<Tick>> {
        let heard = |&ped| Some(self.replica.get(ped)?.state?.0);
        self.peds.iter().map(heard).collect()
    }
}

#[test]
fn a_client_under_the_ceiling_is_unaffected() {
    let mut free = Scene::acked(64, 16);
    free.move_all(1);
    let (mut whole, mut within) = (Vec::new(), Vec::new());
    let expected = free.snapshot(|datagram| whole.push(datagram.to_vec()));

    let mut scene = Scene::acked(64, 16);
    scene.move_all(1);
    let stats = scene.snapshot_within(expected.bytes + 64, |it| within.push(it.to_vec()));
    assert_eq!((stats, within), (expected, whole));
    assert_eq!((stats.records, stats.over_budget), (80, 0));
}

#[test]
fn a_client_over_it_loses_its_most_distant_records() {
    // 60 of them, 20 times a second, are about 12 kB.
    let ceiling = 6_000;
    let mut crowd = Crowd::new(60, ceiling);
    let mut dropped = 0;
    for _ in 0..90 {
        crowd.tick();
    }
    let mut sent = Vec::new();
    for _ in 0..90 {
        let (outflow, bytes) = crowd.tick();
        assert_eq!(outflow.snapshots_skipped, 0);
        assert!(outflow.most_bytes_per_s <= ceiling + 64, "{outflow:?}");
        dropped += outflow.records_dropped;
        sent.push(bytes);
    }
    assert!(dropped > 500, "{dropped} records");
    let whole: usize = sent.iter().sum();
    assert!(whole > 3 * 5_500, "{whole} bytes: the budget is used");

    let heard = crowd.heard();
    let near = heard
        .iter()
        .take_while(|&&tick| tick >= Some(Tick(crowd.now.0 - 2)))
        .count();
    assert!((15..45).contains(&near), "{near} are up to date: {heard:?}");
    assert!(
        heard.windows(2).all(|pair| pair[0] >= pair[1]),
        "nobody before a nearer one: {heard:?}"
    );
}

/// Each datagram is read to its end, and holds exactly what the server takes for sent.
#[test]
fn a_record_is_never_split_across_a_budget_cut() {
    for room in 0..900 {
        let mut scene = Scene::new(20, 8);
        let mut replica = Replica::new(&SnapshotConfig::default());
        for &entity in &scene.entities {
            let kind = match scene.world.kind(entity).expect("live") {
                EntityKind::Ped => sixm_proto::EntityKind::Ped,
                EntityKind::Vehicle => sixm_proto::EntityKind::Vehicle,
            };
            replica.spawned(entity, kind, 1).expect("room");
        }
        let (mut bytes, mut read) = (0, Vec::new());
        let stats = scene.snapshot_within(room, |datagram| {
            bytes += datagram.len();
            let received = replica.receive(datagram).expect("readable");
            read.extend(received.records.iter().map(|it| (it.entity, it.state)));
        });
        assert!(bytes <= room.max(64), "{bytes} of {room}");
        let sent = scene.client.builder.sent();
        assert!(
            read.iter()
                .copied()
                .eq(sent.map(|it| (it.entity, it.state)))
        );
        assert!(
            read.iter()
                .map(|it| it.0)
                .eq(scene.entities[..read.len()].iter().copied())
        );
        assert_eq!(stats.records + stats.over_budget, 28);
        assert!(stats.records > 0, "{room}");
    }
}

/// Not even the echo has room: the snapshots wait, and the connection is not cut.
#[test]
fn a_ceiling_that_is_far_too_low_skips_snapshots() {
    let mut crowd = Crowd::new(60, 300);
    let (mut skipped, mut last) = (0, 0);
    for _ in 0..150 {
        let (outflow, _) = crowd.tick();
        skipped += outflow.snapshots_skipped;
        last = outflow.most_bytes_per_s;
    }
    assert!(skipped > 60, "{skipped}");
    // An echo of the own ped in each tick, and next to nothing else.
    assert!(last < 1_100, "{last}");
}
