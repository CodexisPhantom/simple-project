//! Criterion benchmark for a bit writer/reader field roundtrip (networking.md §6, row 2:
//! `bitbuf_roundtrip` <= 10 ns).
//!
//! Run with `cargo bench -p sixm-proto --bench bitbuf`. The measured unit is one 32-bit
//! field written into a stack buffer and read back, representing the per-field cost paid
//! once per record on the server tick (B5).

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use sixm_proto::{BitReader, BitWriter};

fn bitbuf_roundtrip(c: &mut Criterion) {
    c.bench_function("bitbuf_roundtrip", |b| {
        let mut buf = [0u8; 4];
        b.iter(|| {
            let mut writer = BitWriter::new(&mut buf);
            writer
                .write_bits(black_box(0xDEAD_BEEFu32), 32)
                .expect("32-bit field fits");
            let bytes = writer.finish().expect("finish succeeds");
            let mut reader = BitReader::new(black_box(bytes));
            black_box(reader.read_bits(32).expect("32-bit field reads back"))
        });
    });
}

criterion_group!(benches, bitbuf_roundtrip);
criterion_main!(benches);
