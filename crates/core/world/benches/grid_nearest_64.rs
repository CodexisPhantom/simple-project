//! Cost of one "nearest 64 peds" query over a full world of 2 048 entities.
//!
//! Budget: <= 50 µs (networking.md §6, tests row 13), the interest share of B5. Two layouts: a
//! spread city, and the worst case where every entity stands inside the searched block. Run with
//! `cargo bench -p sixm-world --bench grid_nearest_64`.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use sixm_world::{EntityKind, MAX_ENTITIES, Neighbor, World};

/// A full world on a square lattice of `spacing` metres, visited in a scrambled order.
fn world(spacing: f32) -> World {
    let mut world = World::new();
    let side = 46;
    for index in 0..MAX_ENTITIES {
        let at = index * 1_021 % MAX_ENTITIES;
        let axis = |cell: usize| (cell as f32 - side as f32 / 2.0) * spacing;
        let position = [axis(at % side), axis(at / side), 0.0];
        world
            .spawn(EntityKind::Ped, 1, position, 0.0, 0)
            .expect("fills up to the cap");
    }
    world
}

fn grid_nearest(c: &mut Criterion) {
    let mut out: Vec<Neighbor> = Vec::with_capacity(64);
    for (name, spacing) in [("grid_nearest_64", 25.0), ("grid_nearest_64_crowded", 4.0)] {
        let world = world(spacing);
        let mut query = |at| world.grid().nearest(at, EntityKind::Ped, 64, &mut out);
        query([3.0, 7.0, 1.0]);
        c.bench_function(name, |b| b.iter(|| query(black_box([3.0, 7.0, 1.0]))));
        // Not only what the bench left: a filter skips it.
        assert_eq!(out.len(), 64);
    }
}

criterion_group!(benches, grid_nearest);
criterion_main!(benches);
