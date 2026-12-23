use std::path::PathBuf;

use super::*;
use crate::key::PublicKeySet;
use crate::signature::verify_detached;
use crate::token::Validity;

const NOW: u64 = 1_800_000_000;
const KID: RegisteredKid = RegisteredKid(32_768);

/// A folder of one test, removed at its end.
struct Folder(PathBuf);

impl Folder {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!("sixm-license-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("folder");
        Self(path)
    }

    fn file(&self) -> PathBuf {
        self.0.join("sixm-license.toml")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn services() -> SigningKey {
    SigningKey::from_seed(&[7; 32])
}

fn keys() -> KeySet<RegisteredKid> {
    let mut keys = PublicKeySet::new();
    keys.insert(KID, services().public_key()).expect("key");
    keys
}

/// A license file whose certificate `signer` signs for `identity`, valid for an hour around `NOW`.
fn license(signer: &SigningKey, identity: ServerIdentity) -> LicenseFile {
    let claims = LicenseClaims {
        kid: KID,
        validity: Validity {
            issued_at: NOW - 1_800,
            expires_at: NOW + 1_800,
        },
        license: 5,
        server_key: *identity.public_key().as_bytes(),
        max_players: 64,
    };
    LicenseFile {
        certificate: claims.encode(signer),
        identity,
    }
}

fn good() -> LicenseFile {
    license(&services(), ServerIdentity::generate().expect("random"))
}

fn reason(text: &str) -> DeveloperReason {
    LicenseFile::parse(text).expect_err("refused")
}

#[test]
fn file_round_trip() {
    let folder = Folder::new("round-trip");
    let file = good();
    file.save(&folder.file()).expect("saved");
    let read = LicenseFile::load(&folder.file()).expect("read");
    assert_eq!(read.certificate, file.certificate);
    let claims = read.verify(&keys(), NOW).expect("valid");
    assert_eq!((claims.license, claims.max_players), (5, 64));
}

#[test]
fn identity_survives_round_trip() {
    let folder = Folder::new("identity");
    let file = good();
    file.save(&folder.file()).expect("saved");
    let read = LicenseFile::load(&folder.file()).expect("read");
    let signature = read.identity.sign(b"heartbeat");
    let key = file.identity.public_key();
    verify_detached(key.as_bytes(), b"heartbeat", &signature).expect("the same key");
}

#[test]
fn a_second_save_replaces_the_file_and_what_a_broken_one_left() {
    let folder = Folder::new("again");
    good().save(&folder.file()).expect("saved");
    fs::write(folder.0.join("sixm-license.toml.new"), "half").expect("written");
    let second = good();
    second.save(&folder.file()).expect("saved again");
    let read = LicenseFile::load(&folder.file()).expect("read");
    assert_eq!(read.certificate, second.certificate);
    assert_eq!(fs::read_dir(&folder.0).expect("folder").count(), 1);
}

#[cfg(unix)]
#[test]
fn file_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let folder = Folder::new("mode");
    // An old file that everybody may read must not pass its rights on.
    fs::write(folder.file(), "").expect("written");
    fs::set_permissions(folder.file(), fs::Permissions::from_mode(0o644)).expect("set");
    good().save(&folder.file()).expect("saved");
    let mode = fs::metadata(folder.file())
        .expect("file")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[cfg(windows)]
#[test]
fn file_is_owner_only() {
    let folder = Folder::new("acl");
    fs::write(folder.file(), "").expect("written");
    good().save(&folder.file()).expect("saved");
    let list = std::process::Command::new("icacls")
        .arg(folder.file())
        .output()
        .expect("icacls runs");
    let list = String::from_utf8_lossy(&list.stdout).into_owned();
    // An entry reads `name:(rights)`, with `(I)` when the folder gave it.
    assert_eq!(list.matches(":(").count(), 1, "{list}");
    assert!(list.contains(":(F)"), "{list}");
    LicenseFile::load(&folder.file()).expect("the owner reads it");
}

#[test]
fn missing_file_means_developer() {
    let folder = Folder::new("missing");
    assert_eq!(
        LicenseFile::load(&folder.file()).expect_err("no file"),
        DeveloperReason::MissingFile
    );
    assert_eq!(
        LicenseFile::load(&folder.0).expect_err("a folder"),
        DeveloperReason::Unreadable
    );
}

#[test]
fn expired_certificate_means_developer() {
    let file = good();
    let year = 365 * 24 * 60 * 60;
    assert_eq!(
        file.verify(&keys(), NOW + year),
        Err(DeveloperReason::Expired)
    );
    assert_eq!(
        file.verify(&keys(), NOW - year),
        Err(DeveloperReason::NotYetValid)
    );
}

#[test]
fn foreign_key_means_developer() {
    assert_eq!(
        good().verify(&PublicKeySet::new(), NOW),
        Err(DeveloperReason::ForeignKey)
    );
    let forged = license(
        &SigningKey::from_seed(&[8; 32]),
        ServerIdentity::generate().expect("random"),
    );
    assert_eq!(
        forged.verify(&keys(), NOW),
        Err(DeveloperReason::BadSignature)
    );
}

#[test]
fn another_servers_certificate_means_developer() {
    let copied = LicenseFile {
        identity: ServerIdentity::generate().expect("random"),
        ..good()
    };
    assert_eq!(
        copied.verify(&keys(), NOW),
        Err(DeveloperReason::ServerKeyMismatch)
    );
}

#[test]
fn malformed_file_is_a_reason_not_a_panic() {
    let folder = Folder::new("malformed");
    good().save(&folder.file()).expect("saved");
    let text = fs::read_to_string(folder.file()).expect("text");
    assert!(LicenseFile::parse(&text).is_ok());

    assert_eq!(
        reason(&format!("{text}extra = 1\n")),
        DeveloperReason::UnknownField
    );
    let short = STANDARD.encode([1; 134]);
    for certificate in ["\"%\"", "5", &format!("\"{short}\"")] {
        let seed = STANDARD.encode([1; 32]);
        assert_eq!(
            reason(&format!(
                "certificate = {certificate}\nidentity_key = \"{seed}\"\n"
            )),
            DeveloperReason::MalformedCertificate
        );
    }
    let certificate = STANDARD.encode([1; LICENSE_CERTIFICATE_LEN]);
    assert_eq!(
        reason(&format!(
            "certificate = \"{certificate}\"\nidentity_key = \"AAAA\"\n"
        )),
        DeveloperReason::MalformedIdentity
    );
    // Cut anywhere before the closing quote of its last field, it is not complete.
    for end in 0..text.trim_end().len() {
        assert_eq!(
            reason(&text[..end]),
            DeveloperReason::Unreadable,
            "cut at {end}"
        );
    }
}

/// The key as each form it could leak in.
fn forms(file: &LicenseFile) -> [String; 2] {
    let seed = file.identity.0.seed();
    [STANDARD.encode(seed.as_slice()), format!("{:?}", *seed)]
}

#[test]
fn private_key_never_serialised() {
    let folder = Folder::new("public");
    let file = good();
    file.save(&folder.file()).expect("saved");
    let read = LicenseFile::load(&folder.file()).expect("read");
    let public = read.to_string();
    let table: toml::Table = public.parse().expect("TOML");
    assert_eq!(table.len(), 2);
    for secret in forms(&file) {
        assert!(!public.contains(&secret), "{public}");
    }
}

#[test]
fn debug_does_not_contain_the_key() {
    let file = good();
    let shown = format!("{file:?} {file:#?} {:?}", file.identity);
    let [text, list] = forms(&file);
    let numbers = list.trim_matches(['[', ']']);
    assert!(
        !shown.contains(&text) && !shown.contains(numbers),
        "{shown}"
    );
}
