//! Checks the committed build data against a real 1.0.2.1 image (M1-002).
//!
//! The game cannot be redistributed, so the test is ignored by default. Run it with:
//! `SIXM_GAME_IMAGE=<path to the game image> cargo test -p sixm-gta6 --release --test real_image
//! -- --ignored --nocapture`. The path may name the game executable or the copy a layer prepares
//! in its `cache/images` folder.

use std::time::Instant;

use sixm_gta6::{BuildData, BuildId, Image, image, scan};

#[test]
#[ignore = "needs a local copy of the game image in SIXM_GAME_IMAGE"]
fn committed_build_data_matches_the_real_image() {
    let path = std::env::var_os("SIXM_GAME_IMAGE").expect("SIXM_GAME_IMAGE names the game image");
    let mapped =
        image::lay_out(&std::fs::read(path).expect("read the game image")).expect("a PE file");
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
