//! What has to move together when CEF does: `data/cef.toml`, the generated types and the stand-in for
//! the download crate that their build script names.

use sixm_ui_cef::oldest_version;

const LOCK: &str = include_str!("../../../../Cargo.lock");

/// The `[[package]]` tables of the lock file with this name.
fn locked(name: &str) -> Vec<toml::Table> {
    let lock: toml::Table = LOCK.parse().unwrap();
    let packages = lock["package"].as_array().unwrap().iter();
    packages
        .filter_map(|it| it.as_table())
        .filter(|it| it["name"].as_str() == Some(name))
        .cloned()
        .collect()
}

#[test]
fn the_download_crate_is_our_stand_in() {
    let found = locked("download-cef");
    assert_eq!(
        found.len(),
        1,
        "cef-dll-sys wants another version than the stand-in has"
    );
    assert!(
        !found[0].contains_key("source"),
        "the real download-cef is built: give stubs/download-cef the version that cef-dll-sys wants"
    );
}

#[test]
fn the_types_are_of_the_cef_that_is_named() {
    let sys = locked("cef-dll-sys");
    let [sys] = sys.as_slice() else {
        panic!("one version of the types");
    };
    let cef = format!("+{}", oldest_version());
    let version = sys["version"].as_str().unwrap();
    assert!(version.ends_with(&cef), "{version} and data/cef.toml");
}
