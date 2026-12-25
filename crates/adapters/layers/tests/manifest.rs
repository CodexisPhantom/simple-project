//! Which update manifests are accepted. Every key here is made for the test: the root keys of SixM
//! are never used.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use semver::Version;
use sixm_layers::manifest::{
    Accepted, Manifest, ManifestError, ManifestSignature, ReleaseKeyCert, Request, TRUST_ANCHORS,
    TrustAnchor, verify,
};
use sixm_layers::revocation::Revocations;
use sixm_layers::{Channel, FileDigest};
use sixm_security::{SigningKey, Validity};

/// 2026-02-20, between the two dates of [`MANIFEST`].
const NOW: u64 = 1_771_545_600;
const DAY: u64 = 86_400;
static OWN: Version = Version::new(0, 1, 0);

const MANIFEST: &str = r#"
schema = 1
channel = "stable"
sequence = 42
published = "2026-02-14T09:00:00Z"
expires_at = "2026-03-16T09:00:00Z"
notes_url = "https://example.org/v0.1.0"

[client]
version = "0.1.0"
file = "sixm-client-0.1.0.dll"
sha256 = "b1c0e3f0f5f4a1d2c3b4a5968778695a4b3c2d1e0f9a8b7c6d5e4f3a2b1c0d9e"
size = 4812800
min_layer = "larp/1.1.0"
tested_layers = ["larp/1.1.11", "larp-amd/4.6.1"]

[launcher]
min_version = "0.1.0"

[[launcher.platform]]
target = "x86_64-pc-windows-msvc"
file = "sixm-launcher-0.1.0-windows-x64.exe"
sha256 = "9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d1e0f9a8b"
size = 9437184
"#;

fn root() -> SigningKey {
    SigningKey::from_seed(&[1; 32])
}

fn release() -> SigningKey {
    SigningKey::from_seed(&[2; 32])
}

fn anchor(key: &SigningKey) -> TrustAnchor {
    TrustAnchor {
        key: *key.public_key().as_bytes(),
        retires_after: None,
    }
}

/// A release key that `root` signs from yesterday until in 90 days, and its signature.
fn signed(manifest: &str) -> ManifestSignature {
    let certificate = ReleaseKeyCert {
        root: root().public_key().key_id(),
        key: *release().public_key().as_bytes(),
        validity: Validity {
            issued_at: NOW - DAY,
            expires_at: NOW + 89 * DAY,
        },
    };
    ManifestSignature {
        certificate,
        by_root: root().sign(&certificate.to_bytes()),
        by_release_key: release().sign(manifest.as_bytes()),
    }
}

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

fn request(last: Option<Accepted>) -> Request<'static> {
    Request {
        channel: Channel::Stable,
        own: &OWN,
        now: at(NOW),
        last,
    }
}

fn check(
    manifest: &str,
    signature: &ManifestSignature,
    request: &Request<'_>,
) -> Result<Manifest, ManifestError> {
    let anchors = [anchor(&root())];
    let signature = signature.to_text();
    verify(
        manifest.as_bytes(),
        signature.as_bytes(),
        &anchors,
        &[],
        request,
    )
}

/// A manifest with one change, signed as it should be.
fn changed(from: &str, to: &str) -> Result<Manifest, ManifestError> {
    let manifest = MANIFEST.replacen(from, to, 1);
    assert_ne!(manifest, MANIFEST);
    check(&manifest, &signed(&manifest), &request(None))
}

#[test]
fn valid_manifest_with_matching_channel_verifies() {
    let manifest = check(MANIFEST, &signed(MANIFEST), &request(None)).expect("accepted");
    assert_eq!(manifest.sequence, 42);
    assert_eq!(manifest.client.size, 4_812_800);
    let digest = manifest.client.sha256.to_string();
    assert!(digest.starts_with("b1c0e3f0"), "{digest}");
    assert_eq!(manifest.launcher.platform.len(), 1);
    assert_eq!(manifest.cef, None);
}

#[test]
fn flipped_byte_in_the_manifest_fails_verification() {
    let signature = signed(MANIFEST).to_text();
    for at in 0..MANIFEST.len() {
        let mut bytes = MANIFEST.as_bytes().to_vec();
        bytes[at] ^= 1;
        let anchors = [anchor(&root())];
        let refused = verify(&bytes, signature.as_bytes(), &anchors, &[], &request(None));
        assert!(matches!(refused, Err(ManifestError::Signature)), "{at}");
    }
}

#[test]
fn unknown_key_id_is_a_hard_failure() {
    let signature = signed(MANIFEST).to_text();
    let other = [anchor(&release())];
    for anchors in [&other[..], TRUST_ANCHORS, &[]] {
        let refused = verify(
            MANIFEST.as_bytes(),
            signature.as_bytes(),
            anchors,
            &[],
            &request(None),
        );
        let root = root().public_key().key_id();
        assert!(matches!(refused, Err(ManifestError::UnknownRoot(id)) if id == root));
    }
}

/// Anyone can make a release key and name the root key.
#[test]
fn a_release_key_that_the_root_did_not_sign_is_refused() {
    let attacker = SigningKey::from_seed(&[3; 32]);
    let mut signature = signed(MANIFEST);
    signature.certificate.key = *attacker.public_key().as_bytes();
    signature.by_release_key = attacker.sign(MANIFEST.as_bytes());
    for by_root in [
        signature.by_root,
        attacker.sign(&signature.certificate.to_bytes()),
    ] {
        signature.by_root = by_root;
        let refused = check(MANIFEST, &signature, &request(None));
        assert!(matches!(refused, Err(ManifestError::Certificate(_))));
    }
    // Nor may the holder of a release key make it last longer.
    let mut longer = signed(MANIFEST);
    longer.certificate.validity.expires_at += DAY;
    let refused = check(MANIFEST, &longer, &request(None));
    assert!(matches!(refused, Err(ManifestError::Certificate(_))));
}

#[test]
fn a_release_key_signs_only_while_it_is_valid() {
    let when = |seconds| {
        let request = Request {
            now: at(seconds),
            ..request(None)
        };
        check(MANIFEST, &signed(MANIFEST), &request)
    };
    let early = when(NOW - 2 * DAY).expect_err("too early");
    assert!(matches!(early, ManifestError::ReleaseKeyTooNew(_)));
    let late = when(NOW + 90 * DAY).expect_err("too late").to_string();
    assert!(late.contains("expired on 2026-05-20"), "{late}");
}

#[test]
fn a_damaged_signature_file_is_refused() {
    let text = signed(MANIFEST).to_text();
    let longer = format!("AAAA{text}");
    for file in ["", "no base64!", &text[4..], &longer] {
        let refused = ManifestSignature::parse(file.as_bytes());
        assert!(
            matches!(refused, Err(ManifestError::SignatureFile)),
            "{file}"
        );
    }
    let read = ManifestSignature::parse(text.as_bytes()).expect("read");
    assert_eq!(read, signed(MANIFEST));
}

/// The bytes that the maintainers sign on their tokens. A change here is a new layout.
#[test]
fn the_certificate_has_a_fixed_layout() {
    let bytes = signed(MANIFEST).certificate.to_bytes();
    assert_eq!(bytes.len(), 57);
    assert_eq!(bytes[0], 1);
    assert_eq!(bytes[1..9], *root().public_key().key_id().as_bytes());
    assert_eq!(bytes[9..41], *release().public_key().as_bytes());
    assert_eq!(bytes[41..49], (NOW - DAY).to_le_bytes());
    assert_eq!(bytes[49..], (NOW + 89 * DAY).to_le_bytes());
}

#[test]
fn requested_channel_must_match_the_manifest() {
    let refused = changed("\"stable\"", "\"beta\"");
    let expected = ManifestError::Channel {
        wanted: Channel::Stable,
        found: Channel::Beta,
    };
    assert_eq!(refused.unwrap_err().to_string(), expected.to_string());
}

fn after(sequence: u64, manifest: &str) -> Result<Manifest, ManifestError> {
    let last = Accepted {
        sequence,
        sha256: FileDigest::of(manifest.as_bytes()),
    };
    check(MANIFEST, &signed(MANIFEST), &request(Some(last)))
}

#[test]
fn lower_sequence_is_refused() {
    let refused = after(43, "another one");
    let is_named = matches!(
        refused,
        Err(ManifestError::Replayed {
            last: 43,
            found: 42
        })
    );
    assert!(is_named);
    assert!(after(41, "another one").is_ok());
}

#[test]
fn equal_sequence_different_hash_is_refused() {
    let refused = after(42, "another one");
    assert!(matches!(refused, Err(ManifestError::Rewritten(42))));
    assert!(after(42, MANIFEST).is_ok(), "the same one again");
}

#[test]
fn expired_manifest_is_refused() {
    let when = |now| {
        check(
            MANIFEST,
            &signed(MANIFEST),
            &Request {
                now: at(now),
                ..request(None)
            },
        )
    };
    // 2026-03-16T09:00:00Z
    let end = 1_773_651_600;
    assert!(when(end).is_ok());
    let refused = when(end + 1).expect_err("expired").to_string();
    assert!(refused.contains("2026-03-16"), "{refused}");
}

#[test]
fn retires_after_makes_a_root_anchor_stop_matching() {
    let signature = signed(MANIFEST).to_text();
    let anchors = [TrustAnchor {
        retires_after: Some(Version::new(0, 1, 0)),
        ..anchor(&root())
    }];
    for (own, is_trusted) in [
        (Version::new(0, 1, 0), true),
        (Version::new(0, 1, 1), false),
    ] {
        let request = Request {
            own: &own,
            ..request(None)
        };
        let checked = verify(
            MANIFEST.as_bytes(),
            signature.as_bytes(),
            &anchors,
            &[],
            &request,
        );
        assert_eq!(checked.is_ok(), is_trusted, "{own}");
    }
}

#[test]
fn min_launcher_version_blocks_client_install() {
    let manifest = changed("min_version = \"0.1.0\"", "min_version = \"0.2.0\"");
    let manifest = manifest.expect("the launcher can still update itself");
    let refused = manifest.client_for(&OWN);
    assert!(matches!(refused, Err(ManifestError::LauncherTooOld(needed)) if needed.minor == 2));
    assert!(manifest.client_for(&Version::new(0, 2, 0)).is_ok());
}

#[test]
fn what_the_schema_does_not_know_is_refused() {
    let refused = changed("schema = 1", "schema = 2\nnew = true");
    assert!(matches!(refused, Err(ManifestError::Schema(Some(2)))));
    for (from, to) in [
        ("sequence = 42\n", ""),
        ("sequence = 42", "sequence = -1"),
        ("2026-03-16T09:00:00Z", "soon"),
        ("size = 4812800", "size = 4812800\nurl = \"x\""),
        ("b1c0e3f0", "b1c0e3f"),
        ("b1c0e3f0", "é1c0e3f"),
    ] {
        let refused = changed(from, to);
        assert!(matches!(refused, Err(ManifestError::Parse(_))), "{to}");
    }
}

/// Only at the top, so that a channel can offer more later; inside a table a typo still fails.
#[test]
fn a_part_at_the_top_that_it_does_not_know_is_skipped() {
    let known = changed("sequence = 42", "sequence = 42\nof_later = \"x\"");
    assert_eq!(known.expect("accepted").sequence, 42);
}

#[test]
fn the_client_of_pengvin_has_all_three_files() {
    let digest = "a".repeat(64);
    let file = |name: &str| format!("file = \"{name}\"\nsha256 = \"{digest}\"\nsize = 1\n");
    let table = |library: &str| {
        format!(
            "[pengvin]\nversion = \"0.3.0\"\n[pengvin.library]\n{}[pengvin.helper]\n{}[pengvin.mod]\n{}[launcher]",
            file(library),
            file("sixm-pengvin-0.3.0.helper"),
            file("sixm-pengvin-0.3.0.toml"),
        )
    };
    let manifest = changed("[launcher]", &table("sixm-pengvin-0.3.0.so")).expect("accepted");
    let pengvin = manifest.pengvin.expect("a client for PengVIn");
    assert_eq!(pengvin.version, Version::new(0, 3, 0));
    assert_eq!(pengvin.manifest.file, "sixm-pengvin-0.3.0.toml");

    let refused = changed("[launcher]", &table("../x.so"));
    assert!(
        matches!(refused, Err(ManifestError::FileName(_))),
        "{refused:?}"
    );
    let part = table("x.so").replace("[pengvin.helper]", "[pengvin.other]");
    let refused = changed("[launcher]", &part);
    assert!(
        matches!(refused, Err(ManifestError::Parse(_))),
        "{refused:?}"
    );
}

#[test]
fn a_file_stays_in_its_folder() {
    for name in ["../x.dll", "a/b.dll", "C:x.dll", "", ".hidden", "a\\\\b"] {
        for file in [
            "sixm-client-0.1.0.dll",
            "sixm-launcher-0.1.0-windows-x64.exe",
        ] {
            let refused = changed(file, name);
            assert!(matches!(refused, Err(ManifestError::FileName(_))), "{name}");
        }
    }
}

/// The bytes that the maintainers sign on their tokens. A change here is a new layout.
#[test]
fn the_list_of_revoked_keys_has_a_fixed_layout() {
    let root_id = root().public_key().key_id();
    let mut list = Revocations {
        root: root_id,
        keys: Vec::new(),
    };
    for count in 0..4 {
        let bytes = list.to_bytes();
        assert_eq!(bytes.len(), 9 + 32 * count);
        assert_ne!(bytes.len(), 57, "the length of a certificate");
        assert_eq!((bytes[0], &bytes[1..9]), (2, &root_id.as_bytes()[..]));
        let text = Revocations::to_text(&bytes, &root().sign(&bytes));
        let read = Revocations::verify(text.as_bytes(), &[anchor(&root())], &OWN);
        assert_eq!(read.expect("signed"), list);
        list.keys.push([count as u8; 32]);
    }
}

#[test]
fn a_list_of_revoked_keys_that_no_root_signed_is_refused() {
    let bytes = Revocations {
        root: root().public_key().key_id(),
        keys: vec![*release().public_key().as_bytes()],
    }
    .to_bytes();
    let read = |text: &str, anchors: &[TrustAnchor]| {
        let refused = Revocations::verify(text.as_bytes(), anchors, &OWN);
        refused.expect_err("refused")
    };
    let anchors = [anchor(&root())];
    // The holder of a release key could stop every update with a list of its own.
    let forged = Revocations::to_text(&bytes, &release().sign(&bytes));
    assert!(matches!(
        read(&forged, &anchors),
        ManifestError::Revocation(_)
    ));
    let good = Revocations::to_text(&bytes, &root().sign(&bytes));
    assert!(matches!(read(&good, &[]), ManifestError::UnknownRoot(_)));

    let certificate = signed(MANIFEST);
    let certificate =
        Revocations::to_text(&certificate.certificate.to_bytes(), &certificate.by_root);
    let cut = &bytes[..bytes.len() - 1];
    let cut = Revocations::to_text(cut, &root().sign(cut));
    for text in ["", "no base64!", "AgIC", &certificate, &cut] {
        let refused = read(text, &anchors);
        assert!(matches!(refused, ManifestError::RevocationFile), "{text}");
    }
}
