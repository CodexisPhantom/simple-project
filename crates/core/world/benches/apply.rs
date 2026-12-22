//! Per-update cost of applying one validated [`StateClaim`] to a live entity.
//!
//! Budget: <= 200 ns per applied update (networking.md work order row 13; 8x headroom inside
//! the 1.6 µs per-record share of the 16.6 ms tick at 10 240 records). Run with
//! `cargo bench -p sixm-world --bench apply`; the M0-004 gate compares the criterion estimate
//! against the committed baseline.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use sixm_common::Tick;
use sixm_world::{EntityKind, MovementState, StateClaim, World};

fn apply_update(c: &mut Criterion) {
    let mut world = World::new();
    let entity = world
        .spawn(EntityKind::Ped, 1, [0.0, 0.0, 0.0], 0.0, 0)
        .expect("spawn the benchmark entity");
    let claim = StateClaim {
        position: Some([1.25, 2.5, 3.75]),
        rotation: Some([0.5, 0.0, 0.0]),
        speed: Some(0.25),
        velocity: Some([0.25, 0.0, 0.0]),
        movement: Some(MovementState::Walk),
        health: Some(200),
        flags: Some(1),
    };
    let mut tick = 0u32;

    let mut group = c.benchmark_group("apply");
    group.bench_function("apply_update", |b| {
        b.iter(|| {
            tick = tick.wrapping_add(1);
            let applied = world
                .apply(black_box(entity), black_box(&claim), black_box(Tick(tick)))
                .expect("benchmark entity stays live");
            black_box(applied);
        });
    });
    group.finish();
}

criterion_group!(benches, apply_update);
criterion_main!(benches);
