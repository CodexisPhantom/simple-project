//! A changed file is found by its own hash, before the signature is looked at.

mod common;

use common::{Fixture, SCRIPT, key};

#[test]
fn the_changed_file_is_named_even_when_the_signature_is_wrong_too() {
    let fixture = Fixture::new();
    let mut signature = fixture.sign(&key(1));
    signature.signature[0] ^= 1;
    fixture.flip_byte(SCRIPT);

    let error = signature
        .verify(&fixture.load(), &key(1).public_key())
        .unwrap_err()
        .to_string();
    assert!(
        error.starts_with("server/main.lua is not the file that was signed"),
        "{error}"
    );
}

#[test]
fn a_changed_manifest_is_a_changed_file() {
    let fixture = Fixture::new();
    let signature = fixture.sign(&key(1));
    let manifest = std::fs::read_to_string(fixture.root().join("resource.toml")).unwrap();
    fixture.write("resource.toml", &format!("{manifest}# more\n"));

    let error = signature
        .verify(&fixture.load(), &key(1).public_key())
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("resource.toml is not"), "{error}");
}
