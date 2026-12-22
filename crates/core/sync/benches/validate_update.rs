//! Criterion benchmark for one validated record (B5 share; budget <= 200 ns).
//!
//! Run with `cargo bench -p sixm-sync --bench validate_update`. The record is accepted, which
//! includes writing it to the world: that is the path every honest update takes.

#[path = "../tests/town/mod.rs"]
mod town;

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use sixm_sync::{Limits, Update, Validator, Verdict};
use sixm_telemetry::metrics::Registry;
use sixm_world::{MovementState, StateClaim};
use town::{ANA, Town};

fn validate_update(c: &mut Criterion) {
    let mut town = Town::new();
    let rejects = Registry::new().counter("rejects").expect("new registry");
    let mut validator = Validator::new(Limits::default(), rejects);
    let entity = town.ped(ANA);
    let [x, y, z] = town.world.position(entity).expect("live");
    c.bench_function("validate_update", |b| {
        b.iter(|| {
            town.now += 1;
            let there = (town.now.0 % 2) as f32 * 0.1;
            let update = Update {
                client: ANA,
                entity,
                claim: StateClaim {
                    position: Some([x + there, y, z]),
                    movement: Some(MovementState::Walk),
                    ..StateClaim::default()
                },
                tick: town.now,
            };
            let verdict = validator.receive(
                &mut town.world,
                &mut town.table,
                black_box(&update),
                town.now,
                &mut town.notices,
            );
            assert_eq!(verdict, Verdict::Accept);
        });
    });
}

criterion_group!(benches, validate_update);
criterion_main!(benches);
