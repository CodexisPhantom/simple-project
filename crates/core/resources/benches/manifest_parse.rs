//! Criterion benchmark for `manifest/parse` (scripting.md §6, step 3: <= 1 ms for the full example).
//!
//! Run with `cargo bench -p sixm-resources --bench manifest_parse`. The budget itself is asserted
//! inside the `manifest_fixtures` test body; this benchmark records the same parse for the CI
//! baseline.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use sixm_resources::Manifest;

const FULL: &str = include_str!("../tests/fixtures/full.toml");

fn manifest_parse(c: &mut Criterion) {
    let mut group = c.benchmark_group("manifest");
    group.bench_function("parse", |b| {
        b.iter(|| Manifest::parse(black_box(FULL)).expect("full fixture parses"));
    });
    group.finish();
}

criterion_group!(benches, manifest_parse);
criterion_main!(benches);
