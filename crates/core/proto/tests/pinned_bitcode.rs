//! Checks the committed `Cargo.lock` bitcode version against `PINNED_BITCODE`.

use std::path::PathBuf;

use sixm_proto::PINNED_BITCODE;

fn lock_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../Cargo.lock")
}

fn locked_bitcode_version(lock: &str) -> Option<String> {
    let mut in_package = false;
    let mut saw_bitcode_name = false;
    for line in lock.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_package = line == "[[package]]";
            if in_package {
                saw_bitcode_name = false;
            }
            continue;
        }
        if !in_package {
            continue;
        }
        if line == "name = \"bitcode\"" {
            saw_bitcode_name = true;
            continue;
        }
        if saw_bitcode_name
            && let Some(rest) = line.strip_prefix("version = \"")
            && let Some(version) = rest.strip_suffix('"')
        {
            return Some(version.to_owned());
        }
    }
    None
}

fn check_pin(lock: &str) -> Result<(), String> {
    match locked_bitcode_version(lock) {
        Some(locked) if locked == PINNED_BITCODE => Ok(()),
        Some(locked) => Err(format!(
            "Cargo.lock pins bitcode {locked}, but PINNED_BITCODE is {PINNED_BITCODE}"
        )),
        None => Err(format!(
            "Cargo.lock has no bitcode package; PINNED_BITCODE is {PINNED_BITCODE}"
        )),
    }
}

#[test]
fn cargo_lock_matches_pinned_bitcode() {
    let lock = std::fs::read_to_string(lock_path()).expect("read Cargo.lock");
    if let Err(error) = check_pin(&lock) {
        panic!("{error}");
    }
    assert_eq!(
        locked_bitcode_version(&lock).as_deref(),
        Some(PINNED_BITCODE),
        "locked bitcode must equal PINNED_BITCODE"
    );
}

#[test]
fn different_bitcode_patch_names_both_versions() {
    let edited = "[[package]]\nname = \"bitcode\"\nversion = \"0.6.8\"\n";
    let error = check_pin(edited).expect_err("edited lock must fail");
    assert!(error.contains("0.6.8"), "{error}");
    assert!(error.contains(PINNED_BITCODE), "{error}");
}
