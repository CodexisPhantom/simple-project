//! Criterion benchmark for selecting the set of one client in a full world (B5 share; budget
//! <= 50 µs).
//!
//! Run with `cargo bench -p sixm-sync --bench interest_select_2048`. The 2 048 entities are spread
//! over 700 m x 700 m, which is enough to fill the set from the nine cells around the client. In
//! the crowded case all of them are within 100 m, and most are in another routing bucket.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use sixm_common::{ClientId, SessionId};
use sixm_sync::{InterestConfig, InterestSet, Occupants, SnapshotConfig, spawn_ped};
use sixm_world::{EntityKind, MAX_ENTITIES, PlayerRecord, World};

fn select(c: &mut Criterion, name: &str, side: f32, elsewhere: usize) {
    let mut world = World::new();
    let mut viewer = PlayerRecord::new(ClientId(1), SessionId(1), [side / 2.0, side / 2.0, 0.0]);
    spawn_ped(&mut world, &mut viewer, 1).expect("room");
    for index in 1..MAX_ENTITIES {
        // Two unrelated sweeps over the square.
        let at = |factor: f32| (index as f32 * factor).fract() * side;
        let kind = if index % 5 == 0 {
            EntityKind::Vehicle
        } else {
            EntityKind::Ped
        };
        let position = [at(0.618_034), at(0.414_214), 0.0];
        let bucket = u16::from(index % 8 < elsewhere);
        world.spawn(kind, 1, position, 0.0, bucket).expect("room");
    }
    let mut occupants = Occupants::default();
    occupants.refresh(&world);
    let mut set = InterestSet::new(&SnapshotConfig::default(), InterestConfig::default());
    set.select(&world, &occupants, &viewer);
    assert_eq!(set.members().len(), 80);
    c.bench_function(name, |b| {
        b.iter(|| {
            black_box(set.select(&world, &occupants, black_box(&viewer)));
        });
    });
}

fn interest_select_2048(c: &mut Criterion) {
    select(c, "interest_select_2048", 700.0, 0);
    select(c, "interest_select_2048_crowded", 140.0, 6);
}

criterion_group!(benches, interest_select_2048);
criterion_main!(benches);
