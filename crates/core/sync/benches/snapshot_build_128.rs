//! Criterion benchmark for one tick of snapshots at full load (B5; budget <= 1.5 ms).
//!
//! Run with `cargo bench -p sixm-sync --bench snapshot_build_128`. 128 clients get 80 records
//! each, all of them moving: about 100 ns per record (networking.md §10.3).

#[path = "../tests/scene/mod.rs"]
mod scene;

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use scene::Scene;

const CLIENTS: usize = 128;

fn snapshot_build_128(c: &mut Criterion) {
    let mut scene = Scene::acked(64, 16);
    scene.move_all(1);
    c.bench_function("snapshot_build_128", |b| {
        b.iter(|| {
            for _ in 0..CLIENTS {
                black_box(scene.snapshot(|datagram| {
                    black_box(datagram);
                }));
                // The states moved from stay the same, so every snapshot moves everyone.
                scene.seq = Some(scene.last);
            }
        });
    });
}

criterion_group!(benches, snapshot_build_128);
criterion_main!(benches);
