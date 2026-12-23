//! Cost of one "nearest 64 peds" query over a full world of 2 048 entities, and over twice as many.
//!
//! Budget: <= 50 µs (networking.md §6, tests row 13), the interest share of B5. Two layouts: a
//! spread city, and the worst case where every entity stands inside the searched block. The world
//! ends at 2 048 entities; the case with 4 096 is there to show how the cost grows, and has the
//! same budget. Run with `cargo bench -p sixm-world --bench grid_nearest_64`.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use sixm_common::EntityId;
use sixm_world::{DEFAULT_CELL_SIZE_M, EntityKind, MAX_ENTITIES, Neighbor, SpatialGrid};

/// `count` peds on a square lattice of `spacing` metres, visited in a scrambled order.
fn grid(count: usize, spacing: f32) -> SpatialGrid {
    let mut grid = SpatialGrid::new(DEFAULT_CELL_SIZE_M, count);
    let side = count.isqrt() + 1;
    for index in 0..count {
        let at = index * 1_021 % count;
        let axis = |cell: usize| (cell as f32 - side as f32 / 2.0) * spacing;
        let position = [axis(at % side), axis(at / side), 0.0];
        let entity = EntityId::new(index as u32, 0).expect("a valid slot");
        grid.insert(entity, EntityKind::Ped, position);
    }
    grid
}

fn grid_nearest(c: &mut Criterion) {
    let mut out: Vec<Neighbor> = Vec::with_capacity(64);
    for (name, count, spacing) in [
        ("grid_nearest_64", MAX_ENTITIES, 25.0),
        ("grid_nearest_64_crowded", MAX_ENTITIES, 4.0),
        ("grid_nearest_64_of_4096", 2 * MAX_ENTITIES, 25.0),
        ("grid_nearest_64_of_4096_crowded", 2 * MAX_ENTITIES, 3.0),
    ] {
        let grid = grid(count, spacing);
        let mut query = |at| grid.nearest(at, EntityKind::Ped, 64, &mut out);
        query([3.0, 7.0, 1.0]);
        c.bench_function(name, |b| b.iter(|| query(black_box([3.0, 7.0, 1.0]))));
        // Not only what the bench left: a filter skips it.
        assert_eq!(out.len(), 64);
    }
}

criterion_group!(benches, grid_nearest);
criterion_main!(benches);
