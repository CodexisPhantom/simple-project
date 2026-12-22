//! Fixed cost of one tick with nothing to do.
//!
//! Budget: <= 50 us (networking.md tests row 10), out of the 16.6 ms of B5. Run with
//! `cargo bench -p sixm-world --bench tick`.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use sixm_common::Tick;
use sixm_world::WorldTick;

fn world_tick_empty(c: &mut Criterion) {
    let mut world = WorldTick::default();
    let mut tick = 0u32;
    c.bench_function("world_tick_empty", |b| {
        b.iter(|| {
            tick = tick.wrapping_add(1);
            black_box(world.advance(black_box(Tick(tick)), std::iter::empty()))
        });
    });
}

criterion_group!(benches, world_tick_empty);
criterion_main!(benches);
