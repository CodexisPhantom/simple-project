use std::sync::Arc;

use quinn::rustls::client::WebPkiServerVerifier;
use quinn::rustls::client::danger::ServerCertVerifier;
use quinn::rustls::pki_types::{ServerName, UnixTime};
use quinn::rustls::{RootCertStore, crypto};
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair, PKCS_ED25519};

use super::*;

/// RFC 8032 §7.1, TEST 2, as a DER `SubjectPublicKeyInfo`.
const SPKI: [u8; 44] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00, 0x3d, 0x40, 0x17, 0xc3,
    0xe8, 0x43, 0x89, 0x5a, 0x92, 0xb7, 0x0a, 0xa7, 0x4d, 0x1b, 0x7e, 0xbc, 0x9c, 0x98, 0x2c, 0xcf,
    0x2e, 0xc4, 0x96, 0x8c, 0xc0, 0xcd, 0x55, 0xf1, 0x2a, 0xf4, 0x66, 0x0c,
];
/// `sha256sum` of the key above.
const FINGERPRINT: &str = "deb2ded39dc26fce0e6085b6fc34bf6b5941913bbfe2ea614113cff9e004c170";

fn address(host: &str) -> ServerAddress {
    ServerAddress::new(host, 30120).expect("a valid host")
}

fn fingerprint(byte: u8) -> Fingerprint {
    Fingerprint::from_bytes([byte; 32])
}

#[test]
fn a_fingerprint_is_the_digest_of_the_public_key_info() {
    assert_eq!(Fingerprint::of_spki(&SPKI).to_string(), FINGERPRINT);
    let mut other = SPKI;
    other[43] ^= 1;
    assert_ne!(Fingerprint::of_spki(&other).to_string(), FINGERPRINT);
}

#[test]
fn the_fingerprint_follows_the_key_and_not_the_certificate() {
    let key = KeyPair::generate_for(&PKCS_ED25519).expect("key");
    let certificate = |name: &str| {
        CertificateParams::new(vec![name.to_owned()])
            .and_then(|params| params.self_signed(&key))
            .expect("certificate")
    };
    let (one, two) = (certificate("one"), certificate("two"));
    assert_ne!(one.der(), two.der());
    let expected = Fingerprint::of_spki(&rcgen::PublicKeyData::subject_public_key_info(&key));
    assert_eq!(Fingerprint::of_certificate(one.der()), Ok(expected));
    assert_eq!(Fingerprint::of_certificate(two.der()), Ok(expected));
}

#[test]
fn fingerprints_read_back_and_other_text_is_refused() {
    let parsed: Fingerprint = FINGERPRINT.parse().expect("hexadecimal");
    assert_eq!(parsed.to_string(), FINGERPRINT);
    assert_eq!(FINGERPRINT.to_uppercase().parse(), Ok(parsed));
    for text in [
        "",
        &FINGERPRINT[1..],
        &format!("{FINGERPRINT}0"),
        &format!("+{}", &FINGERPRINT[1..]),
        &format!("é{}", &FINGERPRINT[2..]),
    ] {
        assert_eq!(text.parse::<Fingerprint>(), Err(InvalidFingerprint));
    }
}

#[test]
fn spellings_of_one_host_share_a_pin() {
    assert_eq!(address("Play.Example.org."), address("play.example.org"));
    assert_eq!(address("[2001:DB8:0::1]"), address("2001:db8::1"));
    assert_eq!(address("2001:db8::1").to_string(), "[2001:db8::1]:30120");
    assert_eq!(address("10.0.0.1").to_string(), "10.0.0.1:30120");
    assert_ne!(
        ServerAddress::new("a.org", 1),
        ServerAddress::new("a.org", 2)
    );
    for host in ["", ".", "[]", "a b", "a\nb", "#a", "a/b"] {
        assert_eq!(ServerAddress::new(host, 1), None, "{host:?}");
    }
}

#[test]
fn a_store_survives_its_file_form() {
    let mut store = PinStore::default();
    for (host, byte) in [("b.example.org", 2), ("::1", 3), ("10.0.0.1", 1)] {
        store
            .pin(address(host), fingerprint(byte), 1_700_000_000_000)
            .expect("a new server");
    }
    let text = store.to_string();
    assert_eq!(text.lines().count(), 3);
    assert_eq!(
        text.lines().next(),
        Some(format!("10.0.0.1 30120 {} 1700000000000", fingerprint(1)).as_str())
    );
    assert_eq!(text.parse(), Ok(store));
    assert_eq!("\n \n".parse(), Ok(PinStore::default()));
}

#[test]
fn a_damaged_file_is_refused_whole() {
    let good = format!("a.org 1 {FINGERPRINT} 5\n");
    for (line, reason) in [
        (format!("b.org 1 {FINGERPRINT}"), "expected host"),
        (format!("b.org 1 {FINGERPRINT} 5 6"), "expected host"),
        (format!("b/org 1 {FINGERPRINT} 5"), "invalid host"),
        (format!("b.org 65536 {FINGERPRINT} 5"), "invalid port"),
        ("b.org 1 abcd 5".to_owned(), "invalid fingerprint"),
        (format!("b.org 1 {FINGERPRINT} today"), "invalid date"),
        (format!("A.org 1 {FINGERPRINT} 5"), "pinned twice"),
    ] {
        let error = format!("{good}{line}").parse::<PinStore>().unwrap_err();
        assert_eq!(error.line, 2, "{line}");
        assert!(error.reason.contains(reason), "{line}: {error}");
    }
}

#[test]
fn a_pin_is_never_replaced_in_silence() {
    let mut store = PinStore::default();
    let server = address("a.org");
    assert_eq!(store.pin(server.clone(), fingerprint(1), 10), Ok(()));
    assert_eq!(store.pin(server.clone(), fingerprint(1), 20), Ok(()));
    assert_eq!(
        store.get(&server).map(|pin| pin.first_seen_unix_ms),
        Some(10)
    );
    let changed = IdentityError::Changed {
        address: server.clone(),
        pinned: fingerprint(1),
        presented: fingerprint(2),
    };
    assert_eq!(store.pin(server.clone(), fingerprint(2), 30), Err(changed));

    assert!(store.forget(&server).is_some());
    assert_eq!(store.pin(server.clone(), fingerprint(2), 40), Ok(()));
}

/// A certificate every browser would accept is still refused without a pin.
#[test]
#[allow(deprecated)] // the ring provider, as in `quic.rs`
fn a_certificate_from_a_trusted_authority_is_refused_without_a_pin() {
    let authority_key = KeyPair::generate_for(&PKCS_ED25519).expect("key");
    let mut authority = CertificateParams::new(Vec::new()).expect("parameters");
    authority.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let root = authority.self_signed(&authority_key).expect("authority");
    let key = KeyPair::generate_for(&PKCS_ED25519).expect("key");
    let certificate = CertificateParams::new(vec!["sixm".to_owned()])
        .and_then(|params| params.signed_by(&key, &Issuer::new(authority, &authority_key)))
        .expect("certificate");

    let mut roots = RootCertStore::empty();
    roots.add(root.der().clone()).expect("root");
    let provider = Arc::new(crypto::ring::default_provider());
    let platform = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider)
        .build()
        .expect("verifier");
    let name = ServerName::try_from("sixm").expect("name");
    platform
        .verify_server_cert(certificate.der(), &[], &name, &[], UnixTime::now())
        .expect("trusted by an ordinary verifier");

    let verifier = PinnedServer::new(&PinStore::default(), address("a.org"));
    assert_eq!(verifier.outcome(), None);
    assert!(verifier.verify(certificate.der()).is_err());
    let presented = Fingerprint::of_certificate(certificate.der()).expect("certificate");
    let refused = IdentityError::New {
        address: address("a.org"),
        presented,
    };
    assert_eq!(verifier.outcome(), Some(Err(refused)));
}

#[test]
fn a_certificate_that_cannot_be_read_is_refused_before_any_comparison() {
    let mut store = PinStore::default();
    store
        .pin(address("a.org"), fingerprint(1), 0)
        .expect("a new server");
    let verifier = PinnedServer::new(&store, address("a.org"));
    let reason = verifier.verify(&SPKI).expect_err("not a certificate");
    assert!(reason.contains("cannot be read: "), "{reason}");
    let outcome = verifier.outcome();
    assert!(
        matches!(outcome, Some(Err(IdentityError::Malformed(_)))),
        "{outcome:?}"
    );
}

/// The list of the services has the key alone, and the certificate has it in its usual wrapping.
#[test]
fn a_listed_key_has_the_fingerprint_of_its_certificate() {
    let key = KeyPair::generate_for(&PKCS_ED25519).expect("key");
    let raw = key.public_key_raw().try_into().expect("32 bytes");
    let certificate = CertificateParams::default().self_signed(&key);
    let certificate = certificate.expect("certificate");
    assert_eq!(
        Fingerprint::of_certificate(certificate.der()),
        Ok(Fingerprint::of_ed25519(&raw))
    );
}
