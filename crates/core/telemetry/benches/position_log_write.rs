//! Hot-path cost of encoding one position sample (observability.md §2.4, §6.2).
//!
//! Budget: sample encode <= 100 ns, so ten samples per tick stay inside
//! 1 µs of the 1 ms frame (B1).

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use sixm_telemetry::position_log::{Sample, SampleFlags, format};

fn position_log_write(c: &mut Criterion) {
    let sample = Sample {
        tick: 12_345,
        entity_index: 7,
        entity_generation: 2,
        flags: SampleFlags::OWNER_IS_SELF,
        seat: 255,
        position: [123.45, -678.9, 12.5],
        heading_rad: 1.25,
        speed_mps: 6.5,
    };

    let mut group = c.benchmark_group("position_log_write");
    group.bench_function("sample_encode", |b| {
        b.iter(|| black_box(format::encode_sample(black_box(&sample))));
    });
    group.bench_function("sample_encode_x10", |b| {
        b.iter(|| {
            let mut last = [0u8; format::RECORD_SIZE];
            for _ in 0..10 {
                last = format::encode_sample(black_box(&sample));
            }
            black_box(last)
        });
    });
    group.finish();
}

criterion_group!(benches, position_log_write);
criterion_main!(benches);
