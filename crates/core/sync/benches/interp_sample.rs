//! Criterion benchmark for where one remote entity is shown (B1 share; budget <= 100 ns).
//!
//! Run with `cargo bench -p sixm-sync --bench interp_sample`. The buffer is full and the moment is
//! between the oldest states, which takes the longest to find; a vehicle has the most to mix.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use sixm_common::Tick;
use sixm_proto::{Occupancy, VehicleFlags, VehicleState};
use sixm_sync::interpolation::SAMPLES;
use sixm_sync::{EntityState, InterpolationBuffer, TickTime};

fn interp_sample(c: &mut Criterion) {
    let mut buffer = InterpolationBuffer::new(30);
    for tick in 0..SAMPLES as u32 {
        let state = VehicleState {
            position: [tick as f32, 0.0, 30.0],
            rotation: [tick as f32 * 0.5, 0.1, 6.2],
            velocity: [30.0, 0.0, 0.0],
            flags: VehicleFlags::ENGINE_ON,
            occupancy: Occupancy::EMPTY,
        };
        buffer.push(Tick(tick), &EntityState::Vehicle(state));
    }
    let mut frame = 0;
    c.bench_function("interp_sample", |b| {
        b.iter(|| {
            frame = (frame + 1) % 8;
            let at = TickTime {
                tick: Tick(0),
                fraction: frame as f32 / 8.0,
            };
            buffer.sample(black_box(at))
        });
    });
}

criterion_group!(benches, interp_sample);
criterion_main!(benches);
