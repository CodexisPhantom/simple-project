//! Criterion benchmark for one tick of snapshots at full load (B5; budget <= 1.5 ms).
//!
//! Run with `cargo bench -p sixm-sync --bench snapshot_build_128`. 128 clients get 80 records
//! each, all of them moving, against the snapshot they acked: about 100 ns per record
//! (networking.md §10.3).

#[path = "../tests/scene/mod.rs"]
mod scene;

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use scene::{Client, Scene, named};
use sixm_common::Tick;
use sixm_sync::{SnapshotConfig, View};

const CLIENTS: usize = 128;

fn snapshot_build_128(c: &mut Criterion) {
    let mut scene = Scene::new(64, 16);
    let config = SnapshotConfig::default();
    let mut clients: Vec<_> = (0..CLIENTS).map(|_| Client::new(&config)).collect();
    let entities = named(&scene.entities, &scene.handles);
    let mut step = 0;
    c.bench_function("snapshot_build_128", |b| {
        b.iter(|| {
            step += 1;
            scene.move_all(step);
            scene.occupants.refresh(&scene.world);
            scene.states.refresh(&scene.world);
            let view = View {
                states: &scene.states,
                occupants: &scene.occupants,
                entities: &entities,
                handles: &scene.handles,
            };
            for client in &mut clients {
                black_box(client.snapshot(Tick(step), &view, |datagram| {
                    black_box(datagram);
                }));
                client.ack(client.last);
            }
        });
    });
}

criterion_group!(benches, snapshot_build_128);
criterion_main!(benches);
