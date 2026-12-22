//! Criterion benchmark for one frame of a client with 80 remote entities (B1; budget <= 1 ms).
//!
//! Run with `cargo bench -p sixm-client-core --bench client_frame_80_entities`. Each frame reads a
//! whole snapshot and an echo, and writes a state update: more than any frame of a real session,
//! where most have neither. The game is a fake, which answers faster than a real one. It prints how
//! long each step took, against the split of architecture.md ("One client frame").

#[path = "../tests/crowd/mod.rs"]
mod crowd;

use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

use criterion::{Criterion, criterion_group, criterion_main};
use crowd::Crowd;
use sixm_telemetry::SystemClock;

fn client_frame_80_entities(c: &mut Criterion) {
    let mut crowd = Crowd::new(Arc::new(SystemClock));
    let (mut frames, mut steps) = (0_u32, [0_u32; 4]);
    c.bench_function("client_frame_80_entities", |b| {
        b.iter_custom(|count| {
            let mut spent = Duration::ZERO;
            for _ in 0..count {
                crowd.arrive();
                let started = Instant::now();
                let stats = black_box(crowd.frame());
                spent += started.elapsed();
                frames += 1;
                let took = [
                    stats.inbound_us,
                    stats.local_us,
                    stats.remote_us,
                    stats.outbound_us,
                ];
                steps = std::array::from_fn(|step| steps[step] + took[step]);
            }
            spent
        });
    });
    let [inbound, local, remote, outbound] =
        steps.map(|us| f64::from(us) / f64::from(frames.max(1)));
    println!(
        "mean of {frames} frames: inbound {inbound:.1} us (budget 50), local {local:.1} us \
         (budget 100), remote {remote:.1} us (budget 400), outbound {outbound:.1} us (reserve 100)"
    );
}

criterion_group!(benches, client_frame_80_entities);
criterion_main!(benches);
