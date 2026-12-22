//! Criterion benchmark for selecting the set of one client in a full world (B5 share; budget
//! <= 50 µs).
//!
//! Run with `cargo bench -p sixm-sync --bench interest_select_2048`. The 2 048 entities are spread
//! over 700 m x 700 m, which is enough to fill the set from the nine cells around the client.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use sixm_common::{ClientId, SessionId};
use sixm_sync::{InterestConfig, InterestSet, Occupants, SnapshotConfig, spawn_ped};
use sixm_world::{EntityKind, MAX_ENTITIES, PlayerRecord, World};

fn interest_select_2048(c: &mut Criterion) {
    let mut world = World::new();
    let mut viewer = PlayerRecord::new(ClientId(1), SessionId(1), [350.0, 350.0, 0.0]);
    spawn_ped(&mut world, &mut viewer, 1).expect("room");
    for index in 1..MAX_ENTITIES {
        // Two unrelated sweeps over the square.
        let at = |factor: f32| (index as f32 * factor).fract() * 700.0;
        let kind = if index % 5 == 0 {
            EntityKind::Vehicle
        } else {
            EntityKind::Ped
        };
        let position = [at(0.618_034), at(0.414_214), 0.0];
        world.spawn(kind, 1, position, 0.0, 0).expect("room");
    }
    let mut occupants = Occupants::default();
    occupants.refresh(&world);
    let mut set = InterestSet::new(&SnapshotConfig::default(), InterestConfig::default());
    set.select(&world, &occupants, &viewer);
    assert_eq!(set.members().len(), 80);
    c.bench_function("interest_select_2048", |b| {
        b.iter(|| {
            black_box(set.select(&world, &occupants, black_box(&viewer)));
        });
    });
}

criterion_group!(benches, interest_select_2048);
criterion_main!(benches);
