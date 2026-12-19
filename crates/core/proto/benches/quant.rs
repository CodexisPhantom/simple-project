//! Criterion benchmark for one quantization roundtrip (networking.md §6, row 3:
//! `quantize_roundtrip` <= 10 ns).
//!
//! Run with `cargo bench -p sixm-proto --bench quant`. The measured unit is a ped relative
//! position axis quantized and dequantized, the per-field cost paid once per record on the
//! server tick (B5).

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use sixm_proto::CoordCodec;

fn quantize_roundtrip(c: &mut Criterion) {
    c.bench_function("quantize_roundtrip", |b| {
        let codec = CoordCodec::PED_REL;
        b.iter(|| {
            let quantized = codec.encode(black_box(7.25_f32));
            black_box(codec.decode(black_box(quantized)))
        });
    });
}

criterion_group!(benches, quantize_roundtrip);
criterion_main!(benches);
