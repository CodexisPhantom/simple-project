//! Checks the committed build data against a real 1.0.2.1 image (M1-002).
//!
//! The game cannot be redistributed, so the test is ignored by default. Run it with:
//! `SIXM_GAME_IMAGE=<path to the game image> cargo test -p sixm-gta6 --release --test real_image
//! -- --ignored --nocapture`. The path may name the game executable or the copy a layer prepares
//! in its `cache/images` folder.
#![cfg(windows)]

use std::time::Instant;

use sixm_gta6::{BuildData, BuildId, Image, scan};

fn u16_at(bytes: &[u8], at: usize) -> usize {
    usize::from(u16::from_le_bytes(
        bytes[at..at + 2].try_into().expect("two bytes"),
    ))
}

fn u32_at(bytes: &[u8], at: usize) -> usize {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes")) as usize
}

/// Lay a PE file out as the Windows loader maps it, without running or relocating it.
fn map_sections(file: &[u8]) -> Vec<u8> {
    let nt = u32_at(file, 0x3c);
    let section_count = u16_at(file, nt + 6);
    let optional = nt + 24;
    let size_of_image = u32_at(file, optional + 56);
    let size_of_headers = u32_at(file, optional + 60);
    let first_section = optional + u16_at(file, nt + 20);

    let mut mapped = vec![0; size_of_image];
    mapped[..size_of_headers].copy_from_slice(&file[..size_of_headers]);
    for index in 0..section_count {
        let header = first_section + index * 40;
        let virtual_size = u32_at(file, header + 8);
        let virtual_address = u32_at(file, header + 12);
        let raw_offset = u32_at(file, header + 20);
        let len = u32_at(file, header + 16).min(virtual_size);
        mapped[virtual_address..virtual_address + len]
            .copy_from_slice(&file[raw_offset..raw_offset + len]);
    }
    mapped
}

#[test]
#[ignore = "needs a local copy of the game image in SIXM_GAME_IMAGE"]
fn committed_build_data_matches_the_real_image() {
    let path = std::env::var_os("SIXM_GAME_IMAGE").expect("SIXM_GAME_IMAGE names the game image");
    let mapped = map_sections(&std::fs::read(path).expect("read the game image"));
    // SAFETY: `mapped` holds exactly `len` readable bytes and outlives `image`.
    let image = unsafe { Image::from_mapped(mapped.as_ptr(), mapped.len()) }.expect("parse");
    let id = BuildId::compute(&image).expect("build id");
    let data = BuildData::load_embedded(&id).expect("the committed build file matches");

    let started = Instant::now();
    let bindings = scan::scan(&image, &data.scan_params()).expect("scan");
    let elapsed = started.elapsed();
    println!(
        "build_id={} size_of_image={} pdata_entries={} bound={} scan_ms={:.2}",
        id.stem(),
        image.size_of_image(),
        image.pdata_entries(),
        bindings.len(),
        elapsed.as_secs_f64() * 1000.0
    );

    assert_eq!(bindings.len(), data.scan.expected_natives);
    for name in data.required_names() {
        let native = data.native_id(name).expect("required id");
        assert!(bindings.get(native).is_some(), "{name} is not bound");
    }
}
