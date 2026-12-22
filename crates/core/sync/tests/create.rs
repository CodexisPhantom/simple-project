//! What may be created, and by whom (networking.md §7.6).

use sixm_common::{ClientId, EntityId, SessionId, Tick};
use sixm_proto::{ControlMessage, CoordCodec, CreateDenyReason};
use sixm_sync::{CreateConfig, Creation, Creator, ModelList, Notice, spawn_ped};
use sixm_telemetry::metrics::{Counter, Registry};
use sixm_world::{EntityKind, MAX_ENTITIES, Owner, Ownership, PlayerRecord, World};

const CAR: Creation = Creation {
    kind: EntityKind::Vehicle,
    model: 0x8000_0000_0000_0001,
    position: [1.0, 2.0, 3.0],
    heading: 0.5,
    bucket: 0,
};

/// A world with one player in it, in bucket 3.
struct Workshop {
    world: World,
    creator: Creator,
    player: PlayerRecord,
    notices: Vec<Notice>,
    denied: Counter,
    spawned: Counter,
}

impl Workshop {
    fn new(config: CreateConfig) -> Self {
        Self::with_models(config, None)
    }

    /// The build data names a `car` and a `bus`.
    fn with_models(config: CreateConfig, allowed: Option<&[String]>) -> Self {
        let registry = Registry::new();
        let counter = |name| registry.counter(name).expect("new registry");
        let (denied, spawned) = (counter("denied"), counter("spawned"));
        let build_data = [("car".to_owned(), CAR.model), ("bus".to_owned(), 2)];
        let models = ModelList::new(build_data, allowed);
        let mut world = World::new();
        let mut player = PlayerRecord::new(ClientId(1), SessionId(1), [0.0; 3]);
        player.bucket = 3;
        spawn_ped(&mut world, &mut player, 9).expect("room");
        Self {
            world,
            creator: Creator::new(config, models, denied, spawned),
            player,
            notices: Vec::new(),
            denied,
            spawned,
        }
    }

    fn create(&mut self, creation: &Creation) -> Result<EntityId, CreateDenyReason> {
        self.creator.create(&mut self.world, creation)
    }

    /// What the player gets when it asks for a car at `now`.
    fn ask(&mut self, now: u32) -> Result<EntityId, CreateDenyReason> {
        let (world, player) = (&mut self.world, &self.player);
        let created = self
            .creator
            .request(world, player, &CAR, Tick(now), &mut self.notices);
        let answers = std::mem::take(&mut self.notices);
        match (created, answers.as_slice()) {
            (Some(entity), []) => Ok(entity),
            (None, [answer]) => {
                assert_eq!(answer.client, player.client);
                match answer.message {
                    ControlMessage::EntityCreateDenied { reason } => Err(reason),
                    ref other => panic!("{other:?}"),
                }
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn create_caps() {
    let mut shop = Workshop::new(CreateConfig::default());
    let ped = Creation {
        kind: EntityKind::Ped,
        ..CAR
    };
    for (creation, cap) in [(CAR, 256), (ped, 128)] {
        for _ in 0..cap {
            shop.create(&creation).expect("room");
        }
        let (live, denied) = (shop.world.live_count(), shop.denied.get());
        assert_eq!(shop.create(&creation), Err(CreateDenyReason::CapReached));
        assert_eq!(shop.world.live_count(), live);
        assert_eq!(shop.denied.get(), denied + 1);
    }
    assert_eq!(shop.spawned.get(), 256 + 128);

    // Each bucket has its own, and one that leaves makes room.
    shop.create(&Creation { bucket: 1, ..CAR })
        .expect("another bucket");
    let car = shop.world.entities().find(|&entity| {
        shop.world.kind(entity) == Some(EntityKind::Vehicle) && shop.world.bucket(entity) == Some(0)
    });
    shop.world.despawn(car.expect("a car"));
    shop.create(&CAR).expect("a free place");
}

#[test]
fn create_caps_stop_at_the_world() {
    let mut shop = Workshop::new(CreateConfig {
        vehicles_per_bucket: usize::MAX,
        ..CreateConfig::default()
    });
    while shop.world.live_count() < MAX_ENTITIES {
        shop.create(&CAR).expect("room");
    }
    assert_eq!(shop.create(&CAR), Err(CreateDenyReason::CapReached));
    assert_eq!(shop.world.live_count(), MAX_ENTITIES);
}

/// The ped of a player takes no place of the server's.
#[test]
fn create_caps_leave_players_out() {
    let mut shop = Workshop::new(CreateConfig {
        peds_per_bucket: 1,
        ..CreateConfig::default()
    });
    let ped = Creation {
        kind: EntityKind::Ped,
        bucket: 3,
        ..CAR
    };
    shop.create(&ped).expect("only the player is there");
    assert_eq!(shop.create(&ped), Err(CreateDenyReason::CapReached));
}

#[test]
fn create_allowlist() {
    let only_buses = ["bus".to_owned(), "tank".to_owned()];
    let mut shop = Workshop::with_models(CreateConfig::default(), Some(&only_buses));
    assert_eq!(shop.creator.model_id("bus"), Ok(2));
    // Left out by the operator, then not in the build data.
    for name in ["car", "tank"] {
        let refused = Err(CreateDenyReason::ModelNotAllowed);
        assert_eq!(shop.creator.model_id(name), refused);
    }

    let bus = Creation { model: 2, ..CAR };
    let beyond = CoordCodec::ABSOLUTE.range;
    let live = shop.world.live_count();
    for (creation, reason) in [
        (CAR, CreateDenyReason::ModelNotAllowed),
        // The low half of an allowed id.
        (
            Creation { model: 1, ..CAR },
            CreateDenyReason::ModelNotAllowed,
        ),
        (
            Creation {
                position: [0.0, -beyond, 0.0],
                ..bus
            },
            CreateDenyReason::OutOfBounds,
        ),
        (
            Creation {
                position: [f32::NAN, 0.0, 0.0],
                ..bus
            },
            CreateDenyReason::OutOfBounds,
        ),
        (
            Creation {
                heading: f32::INFINITY,
                ..bus
            },
            CreateDenyReason::OutOfBounds,
        ),
    ] {
        assert_eq!(shop.create(&creation), Err(reason), "{creation:?}");
    }
    assert_eq!((shop.world.live_count(), shop.denied.get()), (live, 7));

    let entity = shop.create(&bus).expect("allowed");
    assert_eq!(shop.world.model(entity), Some(2));
    assert_eq!(shop.world.position(entity), Some(bus.position));
}

#[test]
fn client_create_default_deny() {
    let mut shop = Workshop::new(CreateConfig::default());
    let live = shop.world.live_count();
    for now in [0, 1, 1_000] {
        assert_eq!(shop.ask(now), Err(CreateDenyReason::Disabled));
    }
    assert_eq!((shop.world.live_count(), shop.denied.get()), (live, 3));
}

#[test]
fn a_client_may_create_when_the_operator_says_so() {
    let mut shop = Workshop::new(CreateConfig {
        allow_client_create: true,
        ..CreateConfig::default()
    });
    let first = shop.ask(0).expect("allowed");
    assert_eq!(shop.world.owner(first), Some(Owner::Server));
    assert_eq!(shop.world.ownership(first), Some(Ownership::Held));
    assert_eq!(shop.world.bucket(first), Some(shop.player.bucket));

    assert_eq!(shop.ask(29), Err(CreateDenyReason::RateLimited));
    for now in [30, 60, 90] {
        shop.ask(now).expect("one per second");
    }
    assert_eq!(shop.ask(120), Err(CreateDenyReason::CapReached));
    shop.world.despawn(first);
    shop.ask(121).expect("three are left");

    // Its id goes to the next player, its cars stay.
    let live = shop.world.live_count();
    shop.creator.forget(shop.player.client);
    shop.ask(122).expect("a new player");
    assert_eq!(shop.world.live_count(), live + 1);
}

/// Creating and despawning at once is no way around the rate.
#[test]
fn a_despawned_entity_still_counts_for_the_rate() {
    let mut shop = Workshop::new(CreateConfig {
        allow_client_create: true,
        ..CreateConfig::default()
    });
    let car = shop.ask(0).expect("allowed");
    shop.world.despawn(car);
    assert_eq!(shop.ask(1), Err(CreateDenyReason::RateLimited));
}
