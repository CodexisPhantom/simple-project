//! `resource.sig`: signing a package, reading it back, and refusing what was changed.

mod common;

use common::{Fixture, SCRIPT, key};
use sixm_resources::package::digest::{Entry, hex_encode};
use sixm_resources::signature::SIGNATURE_FILE;
use sixm_resources::{Error, PackageSignature};

#[test]
fn a_signed_package_verifies_after_a_round_trip_through_the_file() {
    let fixture = Fixture::new();
    let signed = fixture.sign(&key(1));

    let read = PackageSignature::read(fixture.root()).unwrap().unwrap();
    assert_eq!(read, signed);
    read.verify(&fixture.load(), &key(1).public_key()).unwrap();

    let paths: Vec<_> = read.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths, ["prices.json", "resource.toml", SCRIPT]);
}

#[test]
fn a_path_with_quotes_or_control_characters_survives_the_file() {
    let mut signature = Fixture::new().sign(&key(1));
    let path = "a \"b\"\n\u{7f}\u{e9}.lua";
    signature.files = vec![Entry::from_bytes(path, b"").unwrap()];
    let read = PackageSignature::parse(&signature.to_toml()).unwrap();
    assert_eq!(read, signature);
}

#[test]
fn a_package_without_the_file_is_not_signed() {
    let fixture = Fixture::new();
    assert_eq!(PackageSignature::read(fixture.root()).unwrap(), None);
}

#[test]
fn one_changed_byte_of_a_script_fails_with_both_digests() {
    let fixture = Fixture::new();
    let signature = fixture.sign(&key(1));
    let expected = hex_encode(&fixture.load().digest);

    fixture.flip_byte(SCRIPT);
    let package = fixture.load();
    let error = signature
        .verify(&package, &key(1).public_key())
        .unwrap_err()
        .to_string();
    assert!(error.contains(SCRIPT), "{error}");
    assert!(error.contains(&expected), "{error}");
    assert!(error.contains(&hex_encode(&package.digest)), "{error}");
}

#[test]
fn one_changed_byte_of_the_signature_fails_with_both_digests() {
    let fixture = Fixture::new();
    let package = fixture.load();
    for index in [0, 31, 32, 63] {
        let mut signature = fixture.sign(&key(1));
        signature.signature[index] ^= 1;
        let error = signature
            .verify(&package, &key(1).public_key())
            .unwrap_err();
        assert!(matches!(error, Error::Signature { .. }), "{error}");
        let digest = hex_encode(&package.digest);
        assert_eq!(error.to_string().matches(&digest).count(), 2, "{error}");
    }
}

#[test]
fn the_signature_of_another_key_or_package_does_not_verify() {
    let fixture = Fixture::new();
    let signature = fixture.sign(&key(1));
    let package = fixture.load();
    assert!(signature.verify(&package, &key(2).public_key()).is_err());

    // Rewriting the list of files to match the changed package does not help.
    fixture.flip_byte(SCRIPT);
    let changed = fixture.load();
    let mut forged = PackageSignature::sign(&changed, &key(2)).unwrap();
    forged.key_id = signature.key_id;
    forged.signature = signature.signature;
    let error = forged
        .verify(&changed, &key(1).public_key())
        .unwrap_err()
        .to_string();
    assert!(error.contains("not one of key"), "{error}");
}

#[test]
fn a_file_added_to_the_package_or_missing_from_it_is_named() {
    let fixture = Fixture::new();
    let mut signature = fixture.sign(&key(1));
    let package = fixture.load();
    let removed = signature.files.remove(0);
    let error = signature.verify(&package, &key(1).public_key());
    assert!(error.unwrap_err().to_string().starts_with("prices.json is"));

    signature.files.push(removed);
    let mut smaller = package;
    smaller.files.remove(0);
    let error = signature.verify(&smaller, &key(1).public_key());
    assert!(error.unwrap_err().to_string().starts_with("prices.json is"));
}

#[test]
fn a_malformed_file_is_refused() {
    let fixture = Fixture::new();
    let text = fixture.sign(&key(1)).to_toml();
    assert!(PackageSignature::parse(&text).is_ok());
    let id = key(1).public_key().key_id().to_string();
    for (from, to) in [
        ("version = 1", "version = 2"),
        ("version = 1", "version = 1\nnote = \"x\""),
        ("base64:", "base64:!"),
        ("base64:", "base64:AAAA"),
        ("size = 2", "size = -2"),
        ("path = \"prices.json\"", "path = \"../prices.json\""),
        ("sha256 = \"", "sha256 = \"0"),
        (id.as_str(), "0123"),
        (id.as_str(), "\u{e9}123456789abcde"),
        ("[[file]]", "[[files]]"),
    ] {
        let changed = text.replace(from, to);
        assert_ne!(changed, text, "{from} is not in the file");
        assert!(PackageSignature::parse(&changed).is_err(), "{from} -> {to}");
    }
    assert!(PackageSignature::parse("not toml").is_err());

    fixture.write(SIGNATURE_FILE, &" ".repeat(512 * 1024 + 1));
    let error = PackageSignature::read(fixture.root()).unwrap_err();
    assert!(matches!(error, Error::FileTooLarge { .. }), "{error}");
}
