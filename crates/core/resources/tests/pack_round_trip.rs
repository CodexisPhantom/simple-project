//! A package comes out of its archive as it went in, and a changed archive is refused.

mod common;

use std::path::Path;
use std::time::Instant;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use common::{Fixture, SCRIPT, key};
use sixm_resources::{
    Config, Installed, PackageSignature, Store, TrustPolicy, hex_encode, load_archive, load_dir,
    pack, read_archive,
};
use sixm_security::ResourceMode;

fn load(archive: &[u8]) -> Result<Installed, String> {
    load_archive(Path::new("a.sixm"), archive, &Config::default()).map_err(|it| it.to_string())
}

/// Where `part` starts in `archive`.
fn find(archive: &[u8], part: &[u8]) -> usize {
    let found = archive.windows(part.len()).position(|it| it == part);
    found.expect("it is in there")
}

#[test]
fn what_is_packed_is_what_is_read() {
    let fixture = Fixture::new();
    let package = fixture.load();
    let archive = pack(&package, None).unwrap();
    assert_eq!(archive, pack(&package, None).unwrap());

    let read = load(&archive).unwrap();
    assert_eq!(read.package.digest, package.digest);
    assert_eq!(read.package.files, package.files);
    assert_eq!(read.package.manifest_raw, package.manifest_raw);
    assert_eq!(read.signature, None);
    // The files are in memory: the folder is not needed any more.
    drop(fixture);
    let script = read.package.read(SCRIPT).unwrap().unwrap();
    assert_eq!(script, b"print('hello')");
}

#[test]
fn an_archive_keeps_its_signature() {
    let fixture = Fixture::new();
    let signature = fixture.sign(&key(1));
    let archive = pack(&fixture.load(), Some(&signature)).unwrap();

    let read = load(&archive).unwrap();
    assert_eq!(read.signature, Some(signature.clone()));
    let public = key(1).public_key();
    signature.verify(&read.package, &public).unwrap();

    // Signing an archive again gives the same one.
    let again = PackageSignature::sign(&read.package, &key(1)).unwrap();
    assert_eq!(pack(&read.package, Some(&again)).unwrap(), archive);
}

#[test]
fn a_changed_file_gives_both_digests() {
    let package = Fixture::new();
    let digest = hex_encode(&package.load().digest);
    let mut archive = pack(&package.load(), None).unwrap();
    let place = find(&archive, b"print('hello')");
    archive[place] ^= 1;

    let error = load(&archive).unwrap_err();
    let (_, digests) = error.split_once("expected digest ").expect("the digests");
    let (expected, actual) = digests.split_once(", actual digest ").expect("both");
    assert_eq!(expected, digest);
    assert_eq!(actual.trim_end_matches(')').len(), 64);
    assert_ne!(actual.trim_end_matches(')'), digest);
}

#[test]
fn no_byte_of_an_archive_can_change() {
    let fixture = Fixture::new();
    fixture.sign(&key(1));
    let signature = PackageSignature::read(fixture.root()).unwrap();
    let archive = pack(&fixture.load(), signature.as_ref()).unwrap();
    for place in 0..archive.len() {
        let mut changed = archive.clone();
        changed[place] ^= 1;
        // The signature is not part of the digest. A changed one is another signature, and the
        // trust policy refuses it.
        if let Ok(read) = load(&changed) {
            let other = read.signature.expect("a signature");
            assert_ne!(Some(&other), signature.as_ref(), "byte {place}");
            assert!(other.verify(&read.package, &key(1).public_key()).is_err());
        }
        assert!(load(&archive[..place]).is_err(), "cut at {place}");
    }
    let mut longer = archive.clone();
    longer.push(0);
    assert!(load(&longer).is_err());
}

#[test]
fn an_archive_holds_what_its_manifest_names() {
    let fixture = Fixture::new();
    let mut package = fixture.load();
    let left_out = package.files.pop().expect("a file");
    package.digest = sixm_resources::digest_package(&package.manifest_raw, &package.files).unwrap();
    let error = load(&pack(&package, None).unwrap()).unwrap_err();
    assert!(error.contains(left_out.path.as_str()), "{error}");

    let mut package = fixture.load();
    fixture.write("more.txt", "more");
    package
        .files
        .push(sixm_resources::PackageFile::from_bytes("more.txt", b"more").unwrap());
    package.digest = sixm_resources::digest_package(&package.manifest_raw, &package.files).unwrap();
    let error = pack(&package, None)
        .and_then(|it| load_archive(Path::new("a.sixm"), &it, &Config::default()).map(|_| ()));
    let error = error.unwrap_err().to_string();
    assert!(error.contains("more.txt"), "{error}");
}

#[test]
fn an_archive_in_the_store_is_installed() {
    let fixture = Fixture::new();
    let signature = fixture.sign(&key(1));
    let archive = pack(&fixture.load(), Some(&signature)).unwrap();
    let store = tempdir("store");
    std::fs::write(store.join("garage.sixm"), &archive).unwrap();
    std::fs::write(store.join("broken.sixm"), b"PK").unwrap();
    std::fs::write(store.join("notes.txt"), b"not looked at").unwrap();

    let config = Config {
        store_root: store.clone(),
        ..Config::default()
    };
    let (read, unusable) = Store::read(&config);
    let names: Vec<_> = read.names().map(ToString::to_string).collect();
    assert_eq!(names, ["garage"]);
    let [broken] = unusable.as_slice() else {
        panic!("one is unusable: {unusable:?}");
    };
    assert!(broken.error.to_string().contains("not a .sixm archive"));

    // A signed archive is as good as a signed folder: only its publisher has to be trusted.
    let installed = read_archive(&store.join("garage.sixm"), &config).unwrap();
    let signer = key(1).public_key();
    let key_id = signer.key_id();
    let policy = format!(
        "[[publisher]]\nkey_id = \"{key_id}\"\npublic_key = \"base64:{}\"\nname = \"Example\"\n\
         [[enabled]]\nname = \"garage\"\nversion = \"1.2.0\"\nkey_id = \"{key_id}\"\n\
         digest = \"sha256:{}\"\n",
        STANDARD.encode(signer.as_bytes()),
        hex_encode(&installed.package.digest),
    );
    for (policy, trusted) in [("", false), (policy.as_str(), true)] {
        let policy = TrustPolicy::parse(policy).unwrap();
        let signature = installed.signature.as_ref();
        let checked = policy.check(&installed.package, signature, ResourceMode::Strict);
        assert_eq!(checked.is_ok(), trusted, "{checked:?}");
    }
    std::fs::remove_dir_all(store).unwrap();
}

#[test]
fn a_package_of_one_megabyte_is_packed_in_time() {
    let fixture = Fixture::new();
    fixture.write("prices.json", &"0123456789abcdef".repeat(1 << 16));
    let mut fastest = f64::MAX;
    for _ in 0..5 {
        let started = Instant::now();
        let archive = pack(&load_dir(fixture.root()).unwrap(), None).unwrap();
        fastest = fastest.min(started.elapsed().as_secs_f64());
        assert!(archive.len() > 1 << 20);
    }
    // The budget is for a release build. Hashing without optimization is many times slower.
    let budget = if cfg!(debug_assertions) { 1.0 } else { 0.05 };
    assert!(fastest <= budget, "{fastest} s");
}

fn tempdir(tag: &str) -> std::path::PathBuf {
    let name = format!("sixm-archive-{tag}-{}", std::process::id());
    let folder = std::env::temp_dir().join(name);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// The name of a resource with a page is the host of its origin (ui.md §2).
#[test]
fn a_resource_with_a_page_is_packed_only_under_a_name_that_has_an_origin() {
    for (name, is_packed) in [("hud", true), ("hud_ui", false)] {
        let fixture = Fixture::new();
        fixture.write(
            "resource.toml",
            &format!(
                "manifest_version = 1\nname = \"{name}\"\nversion = \"1.0.0\"\n\
                 ui_page = \"index.html\"\n"
            ),
        );
        fixture.write("index.html", "<p>");
        match load_dir(fixture.root()) {
            Ok(package) => {
                assert!(is_packed, "{name}");
                pack(&package, None).unwrap();
            }
            Err(error) => {
                let error = error.to_string();
                assert!(!is_packed && error.contains("DNS host label"), "{error}");
            }
        }
    }
}
