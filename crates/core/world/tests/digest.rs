//! The digest of a world, and the golden digest of a scripted run.

use std::fmt::Write as _;
use std::path::Path;

use sixm_common::{EntityId, Tick};
use sixm_world::digest::DIGEST_PERIOD_TICKS;
use sixm_world::{
    EntityKind, PendingUpdate, StateClaim, World, WorldDigest, WorldTick, first_divergence,
};

const GOLDEN: &str = include_str!("golden/scripted_run.digest");

fn world() -> (World, Vec<EntityId>) {
    let mut world = World::new();
    let entities = (0..8u8).map(|n| {
        let position = [f32::from(n) * 10.0, 0.5, 30.0];
        world.spawn(EntityKind::Ped, 1, position, 0.25, 0)
    });
    let entities = entities.collect::<Result<_, _>>().expect("spawned");
    (world, entities)
}

fn update(entity: EntityId, claim: StateClaim) -> PendingUpdate {
    PendingUpdate {
        entity,
        claim,
        tick: Tick(1),
    }
}

/// Ten seconds in which entities move, turn, leave and arrive. Only additions and products, which
/// give the same bits on every platform.
fn scripted_run() -> String {
    let (world, mut entities) = world();
    let mut ticker = WorldTick::new(world);
    let mut file = String::new();
    for tick in 1..=300u32 {
        let updates: Vec<_> = entities
            .iter()
            .map(|&entity| {
                let world = ticker.world();
                let mut position = world.position(entity).expect("live");
                let velocity = [1.5 + entity.index() as f32 * 0.1, -0.7, 0.0];
                for (place, speed) in position.iter_mut().zip(velocity) {
                    *place += speed / 30.0;
                }
                let [heading, ..] = world.rotation(entity).expect("live");
                let claim = StateClaim {
                    position: Some(position),
                    velocity: Some(velocity),
                    rotation: Some([heading * 1.001, 0.0, 0.0]),
                    ..StateClaim::default()
                };
                update(entity, claim)
            })
            .collect();
        ticker.advance(Tick(tick), updates);
        if tick % 70 == 0 {
            let world = ticker.world_mut();
            assert!(world.despawn(entities.remove(2)));
            let position = [tick as f32, 1.0, 2.0];
            let arrived = world.spawn(EntityKind::Vehicle, 2, position, 0.5, 0);
            entities.push(arrived.expect("spawned"));
        }
        if tick % DIGEST_PERIOD_TICKS == 0 {
            let _ = writeln!(file, "{}", WorldDigest::of(ticker.world()));
        }
    }
    file
}

#[test]
fn two_runs_give_the_golden_digest() {
    let file = scripted_run();
    assert_eq!(first_divergence(&file, &scripted_run()), None);
    if let Some(divergence) = first_divergence(GOLDEN, &file) {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("scripted_run.digest");
        std::fs::write(&path, &file).expect("written");
        panic!(
            "{divergence}. If this change is meant, copy {} over the one in tests/golden",
            path.display()
        );
    }
}

#[test]
fn the_digest_of_a_fixed_world_is_known() {
    let (world, _) = world();
    assert_eq!(WorldDigest::of(&world).hash(), 0x356F_5BD5_54D0_B412);
}

#[test]
fn one_bit_of_any_hashed_field_changes_it() {
    let (world, entities) = world();
    let before = WorldDigest::of(&world).to_string();
    let entity = entities[3];
    let flipped = |value: f32| f32::from_bits(value.to_bits() ^ 1);
    let [x, y, z] = world.position(entity).expect("live");
    let [heading, pitch, roll] = world.rotation(entity).expect("live");
    for claim in [
        StateClaim {
            rotation: Some([flipped(heading), pitch, roll]),
            ..StateClaim::default()
        },
        StateClaim {
            position: Some([x, y, flipped(z)]),
            ..StateClaim::default()
        },
        StateClaim {
            velocity: Some([0.0, flipped(0.0), 0.0]),
            ..StateClaim::default()
        },
    ] {
        let mut world = self::world().0;
        world.apply(entity, &claim, Tick(0)).expect("applied");
        let after = WorldDigest::of(&world).to_string();
        let divergence = first_divergence(&before, &after).expect("a difference");
        assert_eq!(divergence.entity, Some("3"), "{claim:?}");
    }
}

#[test]
fn a_reused_slot_changes_it() {
    let (mut world, entities) = world();
    let before = WorldDigest::of(&world);
    let position = world.position(entities[7]).expect("live");
    assert!(world.despawn(entities[7]));
    let id = world.spawn(EntityKind::Ped, 1, position, 0.25, 0);
    assert_eq!(id.expect("spawned").index(), entities[7].index());
    assert_ne!(WorldDigest::of(&world), before, "another generation");
}

#[test]
fn the_order_of_what_happened_does_not_matter() {
    let digest = |order: [usize; 8]| {
        let (world, entities) = world();
        let mut ticker = WorldTick::new(world);
        let updates = order.map(|n| {
            let position = Some([n as f32, 2.0, 3.0]);
            let claim = StateClaim {
                position,
                ..StateClaim::default()
            };
            update(entities[n], claim)
        });
        ticker.advance(Tick(1), updates);
        WorldDigest::of(ticker.world())
    };
    let sorted = digest([0, 1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(digest([5, 2, 7, 0, 1, 6, 3, 4]), sorted);
}
