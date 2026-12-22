//! Which packages the operator's policy lets start.

mod common;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use common::{Fixture, SCRIPT, key};
use sixm_resources::package::digest::hex_encode;
use sixm_resources::{ResourcePackage, TrustPolicy, Trusted, parse_server_cfg};
use sixm_security::SigningKey;
use sixm_security::admission::AdmissionMode::{self, Developer, Licensed};

fn publisher(key: &SigningKey, more: &str) -> String {
    let public = key.public_key();
    format!(
        "[[publisher]]\nkey_id = \"{}\"\npublic_key = \"base64:{}\"\nname = \"Example\"\n{more}\n",
        public.key_id(),
        STANDARD.encode(public.as_bytes())
    )
}

fn enabled(package: &ResourcePackage, key: &SigningKey) -> String {
    format!(
        "[[enabled]]\nname = \"garage\"\nversion = \"1.2.0\"\nkey_id = \"{}\"\ndigest = \"sha256:{}\"\n",
        key.public_key().key_id(),
        hex_encode(&package.digest)
    )
}

/// The reason why the package, signed by key 1, is refused in both modes.
fn refusal(fixture: &Fixture, policy: &str) -> String {
    let signature = fixture.sign(&key(1));
    let policy = TrustPolicy::parse(policy).unwrap();
    let refuse = |mode: AdmissionMode| {
        policy
            .check(&fixture.load(), Some(&signature), mode)
            .unwrap_err()
            .to_string()
    };
    let reason = refuse(Licensed);
    assert_eq!(reason, refuse(Developer), "a signature is always checked");
    assert!(reason.starts_with("garage 1.2.0 may not start"), "{reason}");
    reason
}

#[test]
fn a_package_of_a_trusted_publisher_that_is_enabled_starts() {
    let fixture = Fixture::new();
    let signature = fixture.sign(&key(1));
    let package = fixture.load();
    let text = publisher(&key(1), "") + &enabled(&package, &key(1));
    let policy = TrustPolicy::parse(&text).unwrap();
    for mode in [Licensed, Developer] {
        let trusted = policy.check(&package, Some(&signature), mode).unwrap();
        assert_eq!(trusted, Trusted::Signed(key(1).public_key().key_id()));
    }
}

#[test]
fn an_unknown_key_is_refused() {
    let fixture = Fixture::new();
    let text = publisher(&key(2), "") + &enabled(&fixture.load(), &key(1));
    let reason = refusal(&fixture, &text);
    assert!(reason.contains("is not a trusted one"), "{reason}");
}

#[test]
fn a_revoked_key_is_refused_even_when_server_cfg_trusts_it() {
    let fixture = Fixture::new();
    let text = publisher(&key(1), "revoked = true") + &enabled(&fixture.load(), &key(1));
    let reason = refusal(&fixture, &text);
    assert!(reason.contains("is revoked"), "{reason}");

    let mut policy = TrustPolicy::parse(&text).unwrap();
    policy.trust(&trusted_key_line(&key(1))).unwrap();
    let signature = fixture.sign(&key(1));
    let error = policy.check(&fixture.load(), Some(&signature), Licensed);
    assert!(error.unwrap_err().to_string().contains("is revoked"));
}

#[test]
fn a_version_that_is_not_enabled_is_refused_with_its_digest() {
    let fixture = Fixture::new();
    let package = fixture.load();
    let other = enabled(&package, &key(1)).replace("1.2.0", "1.1.0");
    for text in [
        publisher(&key(1), ""),
        publisher(&key(1), "") + &other,
        publisher(&key(1), "") + &enabled(&package, &key(1)).replace("garage", "shop"),
    ] {
        let reason = refusal(&fixture, &text);
        assert!(reason.contains("version is not enabled"), "{reason}");
        assert!(reason.contains(&hex_encode(&package.digest)), "{reason}");
    }
}

#[test]
fn the_same_version_with_other_contents_is_refused() {
    let fixture = Fixture::new();
    let text = publisher(&key(1), "") + &enabled(&fixture.load(), &key(1));
    // The publisher signs again without changing the version.
    fixture.flip_byte(SCRIPT);
    let reason = refusal(&fixture, &text);
    assert!(reason.contains("enabled with digest"), "{reason}");
}

#[test]
fn a_package_enabled_for_one_publisher_is_not_for_another() {
    let fixture = Fixture::new();
    let text =
        publisher(&key(1), "") + &publisher(&key(2), "") + &enabled(&fixture.load(), &key(2));
    let reason = refusal(&fixture, &text);
    assert!(reason.contains("it is enabled for key"), "{reason}");
}

#[test]
fn a_changed_package_is_refused_in_developer_mode_too() {
    let fixture = Fixture::new();
    let signature = fixture.sign(&key(1));
    let text = publisher(&key(1), "") + &enabled(&fixture.load(), &key(1));
    let policy = TrustPolicy::parse(&text).unwrap();
    fixture.flip_byte(SCRIPT);
    let error = policy.check(&fixture.load(), Some(&signature), Developer);
    assert!(error.unwrap_err().to_string().contains(SCRIPT));
}

#[test]
fn only_developer_mode_starts_an_unsigned_package() {
    let package = Fixture::new().load();
    let policy = TrustPolicy::default();
    let trusted = policy.check(&package, None, Developer).unwrap();
    assert_eq!(trusted, Trusted::Unsigned);
    assert_eq!(trusted.to_string().lines().count(), 1);

    let error = policy.check(&package, None, Licensed).unwrap_err();
    assert!(error.to_string().contains("not signed"), "{error}");
}

fn trusted_key_line(key: &SigningKey) -> sixm_resources::config::server_cfg::TrustedKey {
    let public = key.public_key();
    let encoded = STANDARD.encode(public.as_bytes());
    let line = format!("sv_trusted_key {} {encoded}\n", public.key_id());
    parse_server_cfg(&line).unwrap().trusted_keys.remove(0)
}

#[test]
fn a_key_of_server_cfg_is_a_publisher() {
    let fixture = Fixture::new();
    let signature = fixture.sign(&key(1));
    let package = fixture.load();
    let mut policy = TrustPolicy::parse(&enabled(&package, &key(1))).unwrap();
    assert!(policy.check(&package, Some(&signature), Licensed).is_err());
    policy.trust(&trusted_key_line(&key(1))).unwrap();
    assert!(policy.check(&package, Some(&signature), Licensed).is_ok());
}

#[test]
fn a_malformed_policy_is_refused() {
    let package = Fixture::new().load();
    let good = publisher(&key(1), "") + &enabled(&package, &key(1));
    assert!(TrustPolicy::parse(&good).is_ok());
    let id = key(1).public_key().key_id().to_string();
    let other_id = key(2).public_key().key_id().to_string();
    for (from, to) in [
        ("[[publisher]]", "[[publishers]]"),
        ("name = \"Example\"", "nom = \"Example\""),
        ("name = \"Example\"", "revoked = \"yes\""),
        (id.as_str(), other_id.as_str()),
        ("base64:", "base64:AAAA"),
        ("sha256:", "md5:"),
        ("\"1.2.0\"", "\"1.2\""),
        ("\"garage\"", "\"Garage!\""),
    ] {
        let changed = good.replace(from, to);
        assert_ne!(changed, good, "{from} is not in the policy");
        assert!(TrustPolicy::parse(&changed).is_err(), "{from} -> {to}");
    }
    let twice = good + &enabled(&package, &key(2));
    let error = TrustPolicy::parse(&twice).unwrap_err().to_string();
    assert!(error.contains("garage 1.2.0 is there twice"), "{error}");
}
