//! Hot-path cost of recording a counter and a histogram (observability.md §2.4).
//!
//! Budgets: counter `add` <= 20 ns, histogram `record` <= 40 ns, which is what
//! the 1 µs per frame metrics allowance is derived from. The M0-004 gate
//! compares these numbers against the stored baseline.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use sixm_telemetry::metrics::{PER_FRAME_BOUNDS_US, Registry, names};

fn metrics_record(c: &mut Criterion) {
    let registry = Registry::new();
    let counter = registry
        .counter(names::CLIENT_LOG_LINES_DROPPED_TOTAL)
        .expect("register counter");
    let histogram = registry
        .histogram(names::CLIENT_FRAME_COST_US, PER_FRAME_BOUNDS_US)
        .expect("register histogram");

    let mut group = c.benchmark_group("metrics_record");
    group.bench_function("counter/add", |b| {
        b.iter(|| {
            for _ in 0..20 {
                counter.add(black_box(1));
            }
        });
    });
    group.bench_function("histogram/record", |b| {
        b.iter(|| histogram.record(black_box(750)));
    });
    group.finish();
}

criterion_group!(benches, metrics_record);
criterion_main!(benches);
