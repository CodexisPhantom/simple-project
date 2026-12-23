//! Criterion benchmark of the native scan (game-adapter.md §8; budget <= 50 ms).
//!
//! Run with `cargo bench -p sixm-gta6 --bench scan_cold`. The image is made up, with the numbers of
//! 1.0.2.1: 40 MB of code, 299,257 functions and 6,820 natives among them. The scan runs once, on
//! the worker thread, before the first detour.

use std::hint::black_box;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use sixm_gta6::{Image, ScanParams, scan};

const FUNCTIONS: usize = 299_257;
const NATIVES: usize = 6_820;
const TEXT: usize = 0x1000;
const TEXT_LEN: usize = 40 << 20;
const FUNCTION_LEN: usize = 128;
const COLD_LEN: usize = 32;
const NT: usize = 0x80;
const OPTIONAL: usize = NT + 24;
const SECTIONS: usize = OPTIONAL + 0xf0;

fn put(image: &mut [u8], at: usize, value: usize) {
    image[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
}

/// A PE image as Windows maps it: headers, `.text`, and the exception directory after it.
fn image() -> Vec<u8> {
    let directory = TEXT + TEXT_LEN;
    let mut image = vec![0; directory + FUNCTIONS * 12];
    let len = image.len();
    image[..2].copy_from_slice(b"MZ");
    put(&mut image, 0x3c, NT);
    image[NT..NT + 4].copy_from_slice(b"PE\0\0");
    image[NT + 6] = 1; // One section.
    image[NT + 20] = 0xf0; // Size of the optional header.
    image[OPTIONAL..OPTIONAL + 2].copy_from_slice(&0x20b_u16.to_le_bytes());
    put(&mut image, OPTIONAL + 56, len);
    put(&mut image, OPTIONAL + 60, 0x400);
    put(&mut image, OPTIONAL + 108, 16);
    put(&mut image, OPTIONAL + 136, directory);
    put(&mut image, OPTIONAL + 140, FUNCTIONS * 12);
    image[SECTIONS..SECTIONS + 5].copy_from_slice(b".text");
    put(&mut image, SECTIONS + 8, TEXT_LEN);
    put(&mut image, SECTIONS + 12, TEXT);

    let cold = TEXT + FUNCTIONS * FUNCTION_LEN;
    let mut natives = 0;
    for function in 0..FUNCTIONS {
        let begin = TEXT + function * FUNCTION_LEN;
        put(&mut image, directory + function * 12, begin);
        put(
            &mut image,
            directory + function * 12 + 4,
            begin + FUNCTION_LEN,
        );
        // Code that does not look like a native: the scan reads its whole window.
        image[begin..begin + FUNCTION_LEN].fill(0x83);
        if function % (FUNCTIONS / NATIVES) == 0 && natives < NATIVES {
            let cold = cold + natives * COLD_LEN;
            natives += 1;
            image[begin + 0x18..begin + 0x1e].copy_from_slice(&[0x83, 0x79, 0x10, 0, 0x0f, 0x88]);
            put(&mut image, begin + 0x1e, cold - (begin + 0x22));
            image[cold..cold + 2].copy_from_slice(&[0x48, 0xb8]);
            image[cold + 2..cold + 10].copy_from_slice(&(natives as u64).to_le_bytes());
        }
    }
    image
}

fn scan_cold(c: &mut Criterion) {
    let bytes = image();
    // SAFETY: `bytes` holds exactly `len` readable bytes and outlives `image`.
    let image = unsafe { Image::from_mapped(bytes.as_ptr(), bytes.len()) }.expect("an image");
    let params = ScanParams::DEFAULT;
    assert_eq!(scan(&image, &params).expect("a scan").len(), NATIVES);
    c.bench_function("scan_cold", |b| {
        b.iter(|| black_box(scan(&image, &params).expect("a scan").len()));
    });
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .sample_size(20)
        .warm_up_time(Duration::from_millis(500))
        .measurement_time(Duration::from_secs(3));
    targets = scan_cold
}
criterion_main!(benches);
