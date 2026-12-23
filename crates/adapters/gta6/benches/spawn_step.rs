//! Criterion benchmarks of a tick in which the game works on one ped or one vehicle (game-adapter.md §14).
//!
//! Run with `cargo bench -p sixm-gta6 --bench spawn_step`. The game is made up, as in `invoker_call`.

#[expect(dead_code, reason = "some is for the other benchmark")]
mod made_up;

use std::sync::Arc;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use made_up::{Heap, Here, OBJECT, TYPE};
use sixm_game_api::{EntityKind, Heading, ModelKey, Vec3};
use sixm_gta6::{SpawnMetrics, SpawnRequest, Spawner};
use sixm_telemetry::SystemClock;
use sixm_telemetry::metrics::Registry;

fn poll(criterion: &mut Criterion, name: &str, kind: EntityKind) {
    let mut data = made_up::data();
    (data.spawn.ped.task_type, data.spawn.vehicle.task_type) = (TYPE, TYPE);
    // It never ends, and is never late.
    data.spawn.timeout_frames = 1 << 40;
    let heap = Heap::with_program(&data.program);
    let process = Here {
        slots: heap.at(0),
        pin: heap.at(0) + data.spawn.pin_rva,
    };
    let mut invoker = made_up::invoker(&data, process);
    let metrics = SpawnMetrics::register(&Registry::new()).expect("new names");
    let mut spawner = Spawner::new(&data, heap.image(), metrics, Arc::new(SystemClock));
    let request = SpawnRequest {
        kind,
        // The natives answer with their first argument, so this is the task they return.
        model: ModelKey(heap.at(OBJECT) as u64),
        position: Vec3::default(),
        heading: Heading::default(),
    };
    spawner.spawn(request).expect("there is room");
    let mut tick = || {
        spawner.next_tick();
        while spawner.waiting() > 0 {
            spawner.step_next(&mut invoker);
        }
        spawner.pins().in_flight
    };
    // It asks for the model, and then calls the native.
    assert_eq!((tick(), tick()), (0, 1));
    criterion.bench_function(name, |bencher| {
        bencher.iter(|| assert_eq!(tick(), 1));
    });
}

fn spawn_step(criterion: &mut Criterion) {
    poll(criterion, "spawn_step", EntityKind::Ped);
    poll(criterion, "vehicle_poll", EntityKind::Vehicle);
}

criterion_group! {
    name = benches;
    config = Criterion::default().measurement_time(Duration::from_secs(2));
    targets = spawn_step
}
criterion_main!(benches);
