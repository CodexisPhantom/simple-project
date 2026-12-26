//! From an update server to the files on this computer, and everything that stops on the way.
#![cfg(feature = "install")]

mod common;
#[path = "common/server.rs"]
mod server;

use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::SystemTime;

use common::Folder;
use semver::Version;
use server::{Server, anchor, archive, archive_with, release, root};
use sixm_layers::ClientFiles;
use sixm_layers::cef::{self, CefState, CefStatus};
use sixm_layers::install::install;
use sixm_layers::manifest::{Accepted, Artifact, ManifestError, Request};
use sixm_layers::update::{Present, Step, download, fetch_manifest, plan_update};
use sixm_layers::{Channel, Download, Error, FileDigest, InstallPlan, Manifest, ModsFolders};
use zip::CompressionMethod;

static OWN: Version = Version::new(0, 1, 0);
const CLIENT: &[u8] = b"a client from the server";

/// For a launcher that knows of no revoked key.
fn fetch(server: &Server, last: Option<Accepted>) -> Result<(Manifest, Accepted), Error> {
    fetch_knowing(server, &Folder::new().0.join("revoked"), last)
}

fn fetch_knowing(
    server: &Server,
    revoked: &Path,
    last: Option<Accepted>,
) -> Result<(Manifest, Accepted), Error> {
    let request = Request {
        channel: Channel::Stable,
        own: &OWN,
        now: SystemTime::now(),
        last,
    };
    fetch_manifest(server, &[anchor()], revoked, &request)
}

/// A server with one client, and the manifest about it.
fn with_client() -> (Server, Manifest) {
    let server = Server::offering(1, ("0.2.0", CLIENT), None);
    let (manifest, _) = fetch(&server, None).expect("accepted");
    (server, manifest)
}

fn get(server: &Server, artifact: &Artifact, into: &Path) -> Result<std::path::PathBuf, Error> {
    download(server, Channel::Stable, artifact.into(), into, &mut |_| {
        true
    })
}

fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut names: Vec<_> = entries
        .map(|it| it.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn download_writes_bytes_into_the_updates_dir() {
    let folder = Folder::new();
    let into = folder.0.join("SixM").join("updates");
    let (server, manifest) = with_client();
    let mut heard = Vec::new();
    let mut progress = |bytes| {
        heard.push(bytes);
        true
    };
    let remote = (&manifest.client).into();
    let path = download(&server, Channel::Stable, remote, &into, &mut progress).expect("there");
    assert_eq!(path, into.join("client-0.2.0.bin.part"));
    assert_eq!(fs::read(&path).expect("a file"), CLIENT);
    assert_eq!(heard, [CLIENT.len() as u64]);

    // Again, over what is left from the last time.
    get(&server, &manifest.client, &into).expect("there");
    assert_eq!(names(&into), ["client-0.2.0.bin.part"]);
}

#[test]
fn wrong_sha256_is_refused_before_install() {
    let folder = Folder::new();
    let (server, manifest) = with_client();
    server.put("client-0.2.0.bin", b"a client from elsewhere.");
    let before = server.requests();
    let refused = get(&server, &manifest.client, &folder.0);
    assert!(
        matches!(refused, Err(Error::DigestMismatch { .. })),
        "{refused:?}"
    );
    assert_eq!(server.requests(), before + 1, "it would not get better");
    assert_eq!(names(&folder.0), [""; 0]);
}

#[test]
fn truncated_body_is_refused() {
    let folder = Folder::new();
    let (server, manifest) = with_client();
    // The server does not say how long the file is.
    *server.length.lock().expect("no panic") = Some(None);
    for bytes in [&CLIENT[..5], &[CLIENT, b" and more"].concat()] {
        server.put("client-0.2.0.bin", bytes);
        let refused = get(&server, &manifest.client, &folder.0).expect_err("another length");
        let text = refused.to_string();
        let found = bytes.len().min(CLIENT.len() + 1);
        assert!(text.contains(&format!(" {found} bytes")), "{text}");
        assert!(text.contains(&CLIENT.len().to_string()), "{text}");
        assert_eq!(names(&folder.0), [""; 0]);
    }
}

#[test]
fn implausible_size_is_refused() {
    let folder = Folder::new();
    let (server, manifest) = with_client();
    *server.length.lock().expect("no panic") = Some(Some(10 * CLIENT.len() as u64));
    let mut is_moved = false;
    let mut progress = |_| {
        is_moved = true;
        true
    };
    let remote = (&manifest.client).into();
    let refused = download(&server, Channel::Stable, remote, &folder.0, &mut progress);
    assert!(
        matches!(refused, Err(Error::Length { found: 240, .. })),
        "{refused:?}"
    );
    assert!(!is_moved);
    assert_eq!(names(&folder.0), [""; 0]);
}

#[test]
fn a_cancelled_download_leaves_nothing() {
    let folder = Folder::new();
    let (server, manifest) = with_client();
    let remote = (&manifest.client).into();
    let ended = download(&server, Channel::Stable, remote, &folder.0, &mut |_| false);
    assert!(matches!(ended, Err(Error::Cancelled)), "{ended:?}");
    assert_eq!(names(&folder.0), [""; 0]);
}

#[test]
fn second_attempt_recovers_from_a_transient_failure() {
    let folder = Folder::new();
    let (server, manifest) = with_client();
    server.fail(1);
    fetch(&server, None).expect("the second time");
    server.fail(1);
    get(&server, &manifest.client, &folder.0).expect("the second time");
}

#[test]
fn two_failures_report_and_change_nothing() {
    let folder = Folder::new();
    let (server, manifest) = with_client();
    server.fail(2);
    let failed = get(&server, &manifest.client, &folder.0).expect_err("no server");
    let text = failed.to_string();
    assert!(
        text.contains("client-0.2.0.bin") && text.contains("no route"),
        "{text}"
    );
    assert_eq!(names(&folder.0), [""; 0]);
    server.fail(2);
    let failed = fetch(&server, None);
    assert!(matches!(failed, Err(Error::Source { .. })), "{failed:?}");
    assert_eq!(
        server.failures.load(Ordering::Relaxed),
        0,
        "no third attempt"
    );
}

#[test]
fn an_older_manifest_is_refused_after_a_newer_one() {
    let server = Server::offering(2, ("0.2.0", CLIENT), None);
    let (_, last) = fetch(&server, None).expect("accepted");
    assert_eq!(last.sequence, 2);
    fetch(&server, Some(last)).expect("the same one again");
    server.offer(1, ("0.1.0", CLIENT), None);
    let refused = fetch(&server, Some(last));
    assert!(
        matches!(
            refused,
            Err(Error::Manifest(ManifestError::Replayed { .. }))
        ),
        "{refused:?}"
    );
}

#[test]
fn revoked_key_keeps_installed_dll() {
    let folder = Folder::new();
    let revoked = folder.0.join("data").join("revoked");
    let (server, manifest) = with_client();
    let download = Download {
        path: get(&server, &manifest.client, &folder.0.join("updates")).expect("downloaded"),
        version: manifest.client.version.clone(),
        sha256: manifest.client.sha256,
    };
    let folders = ModsFolders {
        folders: vec![folder.0.join("mods")],
        install: folder.0.join("mods"),
        client: Default::default(),
    };
    let installed = install(&InstallPlan::new(&folders), &download).expect("installed");
    let (_, last) = fetch_knowing(&server, &revoked, None).expect("accepted");
    assert!(!revoked.exists(), "nothing to remember");

    // The thief can sign manifests, but no list.
    server.offer(2, ("0.3.0", b"a client of a thief"), None);
    server.revoke(&release());
    let forged = fetch_knowing(&server, &revoked, Some(last));
    let is_forged = matches!(forged, Err(Error::Manifest(ManifestError::Revocation(_))));
    assert!(is_forged, "{forged:?}");
    assert!(!revoked.exists());

    let refused = |why: &str| {
        let refused = fetch_knowing(&server, &revoked, Some(last));
        let is_revoked = matches!(
            refused,
            Err(Error::Manifest(ManifestError::ReleaseKeyRevoked(id)))
                if id == release().public_key().key_id()
        );
        assert!(is_revoked, "{why}: {refused:?}");
        assert_eq!(fs::read(&installed.path).expect("the client"), CLIENT);
    };
    server.revoke(&root());
    refused("the list is there");
    let known = fs::read(&revoked).expect("remembered");
    refused("again");
    assert_eq!(fs::read(&revoked).expect("remembered"), known, "once");
    server.remove("revoked.sig");
    refused("the thief leaves the list out");
    server.offer(3, ("0.4.0", b"a client of a thief"), None);
    refused("with a new manifest");
}

#[test]
fn a_list_of_revoked_keys_that_does_not_come_stops_the_update() {
    let (server, _) = with_client();
    server.fail(2);
    let failed = fetch(&server, None).expect_err("no server").to_string();
    assert!(failed.contains("revoked.sig"), "{failed}");
    let before = server.requests();
    fetch(&server, None).expect("there is none");
    assert_eq!(server.requests(), before + 3, "it is asked for once");
}

/// The launcher was killed while it wrote.
#[test]
fn a_line_that_broke_off_loses_no_other_key() {
    let folder = Folder::new();
    let (server, _) = with_client();
    let revoked = folder.file("revoked", b"\nAgICAgI");
    fetch_knowing(&server, &revoked, None).expect("accepted");
    server.revoke(&root());
    fetch_knowing(&server, &revoked, None).expect_err("revoked");
    server.remove("revoked.sig");
    fetch_knowing(&server, &revoked, None).expect_err("still revoked");
}

#[test]
fn plan_lists_launcher_client_cef_in_order() {
    let server = Server::offering(1, ("0.2.0", CLIENT), Some(("133.0.0", b"a bundle")));
    let (manifest, _) = fetch(&server, None).expect("accepted");
    let mut present = Present {
        files: ClientFiles::Dll,
        client: Some(FileDigest::of(b"an older client")),
        cef: Some(Version::new(132, 0, 0)),
        needs_cef: true,
    };
    let steps = plan_update(&present, &manifest, &Version::new(0, 0, 9));
    assert_eq!(steps, [Step::Launcher, Step::Client, Step::Cef]);
    // Nobody needs the bundle yet.
    present.needs_cef = false;
    assert_eq!(plan_update(&present, &manifest, &OWN), [Step::Client]);
}

/// The same CEF with a helper that speaks another protocol is another bundle.
#[test]
fn a_bundle_for_another_protocol_is_fetched_with_the_client() {
    let server = Server::offering(1, ("0.2.0", CLIENT), Some(("133.0.0+4", b"a bundle")));
    let (manifest, _) = fetch(&server, None).expect("accepted");
    let mut present = Present {
        cef: Some(Version::parse("133.0.0+3").expect("a version")),
        needs_cef: true,
        ..Present::default()
    };
    assert_eq!(
        plan_update(&present, &manifest, &OWN),
        [Step::Client, Step::Cef]
    );
    present.cef = manifest.cef.as_ref().map(|it| it.version.clone());
    assert_eq!(plan_update(&present, &manifest, &OWN), [Step::Client]);
}

#[test]
fn equal_versions_plan_nothing() {
    let server = Server::offering(1, ("0.2.0", CLIENT), Some(("133.0.0", b"a bundle")));
    let (manifest, _) = fetch(&server, None).expect("accepted");
    let present = Present {
        files: ClientFiles::Dll,
        client: Some(FileDigest::of(CLIENT)),
        cef: Some(Version::new(133, 0, 0)),
        needs_cef: true,
    };
    assert_eq!(plan_update(&present, &manifest, &OWN), []);
}

#[test]
fn staged_file_is_reverified_before_install() {
    let folder = Folder::new();
    let mods = folder.0.join("mods");
    let plan = InstallPlan::new(&ModsFolders {
        folders: vec![mods.clone()],
        install: mods.clone(),
        client: Default::default(),
    });
    let (server, manifest) = with_client();
    let path = get(&server, &manifest.client, &folder.0.join("updates")).expect("there");
    fs::write(&path, b"a client from elsewhere.").expect("another program does this");
    let download = Download {
        path,
        version: manifest.client.version.clone(),
        sha256: manifest.client.sha256,
    };
    let refused = install(&plan, &download);
    assert!(
        matches!(refused, Err(Error::DigestMismatch { .. })),
        "{refused:?}"
    );
    assert_eq!(names(&mods), [""; 0]);
}

/// An archive on the disk, and what a manifest says about it.
fn bundle(folder: &Folder, version: &str, bytes: &[u8]) -> (std::path::PathBuf, Artifact) {
    let server = Server::offering(1, ("0.2.0", CLIENT), Some((version, bytes)));
    let (manifest, _) = fetch(&server, None).expect("accepted");
    let artifact = manifest.cef.expect("a bundle");
    let path = get(&server, &artifact, &folder.0.join("updates")).expect("there");
    (path, artifact)
}

#[test]
fn cef_bundle_installs_from_the_manifest() {
    let folder = Folder::new();
    let root = folder.0.join("cef");
    let files: [(&str, &[u8]); 3] = [
        ("libcef.dll", b"the browser"),
        ("locales/", b""),
        ("locales/en-US.pak", b"its words"),
    ];
    let (old, artifact) = bundle(&folder, "132.0.0", &archive(&files));
    cef::install(&old, &artifact, &OWN, &root).expect("installed");
    let version = Version::parse("133.0.0+3").expect("a version");
    let (new, artifact) = bundle(&folder, "133.0.0+3", &archive(&files));
    let place = cef::install(&new, &artifact, &OWN, &root).expect("installed");

    assert_eq!(place, root.join("133.0.0+3"));
    assert_eq!(names(&root), ["132.0.0", "133.0.0+3"]);
    let receipt = fs::read_to_string(place.join("version.txt")).expect("a receipt");
    let expected = format!(
        "cef-version 133.0.0+3\nsha256:{} libcef.dll\nsha256:{} locales/en-US.pak\n\
         sixm-build 0.1.0\n",
        FileDigest::of(b"the browser"),
        FileDigest::of(b"its words")
    );
    assert_eq!(receipt, expected);
    assert!(cef::is_whole(&root, &version));

    // Without the receipt, or a file in it, the bundle is not whole. A new one takes its place.
    for file in ["version.txt", "locales/en-US.pak"] {
        fs::remove_file(place.join(file)).expect("removed");
        assert!(!cef::is_whole(&root, &version), "{file}");
        cef::install(&new, &artifact, &OWN, &root).expect("repaired");
        assert!(cef::is_whole(&root, &version), "{file}");
        assert_eq!(names(&root), ["132.0.0", "133.0.0+3"]);
    }
    cef::remove_others(&root, Some(&version));
    assert_eq!(names(&root), ["133.0.0+3"]);
    cef::remove_others(&root, None);
    assert_eq!(names(&root), [""; 0]);
}

#[test]
fn hostile_archive_paths_are_refused() {
    for method in [CompressionMethod::DEFLATE, CompressionMethod::XZ] {
        refuses_hostile_paths(method);
    }
}

fn refuses_hostile_paths(method: CompressionMethod) {
    let folder = Folder::new();
    let root = folder.0.join("cef");
    let good: &[(&str, &[u8])] = &[("libcef.dll", b"the browser")];
    let (path, artifact) = bundle(&folder, "133.0.0", &archive_with(method, good));
    cef::install(&path, &artifact, &OWN, &root).expect("installed");
    let zeros = vec![0; 1 << 20];
    let hostile: [(&str, &[u8]); 9] = [
        ("../evil.dll", b""),
        ("..\\evil.dll", b""),
        ("/evil.dll", b""),
        ("C:\\evil.dll", b""),
        ("locales/../../evil.dll", b""),
        ("libcef.dll:evil", b""),
        ("->evil.dll", b""),
        ("Version.txt", b"cef-version 133.0.0"),
        ("zeros.pak", &zeros),
    ];
    for (name, bytes) in hostile {
        let bytes = archive_with(method, &[("libcef.dll", b"another browser"), (name, bytes)]);
        let (path, artifact) = bundle(&folder, "133.0.0", &bytes);
        let refused = cef::install(&path, &artifact, &OWN, &root).expect_err(name);
        let text = refused.to_string();
        let entry = name.trim_start_matches("->");
        assert!(matches!(refused, Error::ArchiveEntry { .. }), "{text}");
        assert!(text.contains(entry), "{text}");
        assert_eq!(names(&root), ["133.0.0"], "{name}");
        let kept = fs::read(root.join("133.0.0").join("libcef.dll"));
        assert_eq!(kept.expect("still there"), b"the browser", "{name}");
    }
    let names = names(&folder.0);
    assert_eq!(names, ["cef", "updates"], "nothing outside");
}

/// The browser bundle is packed with xz.
#[test]
fn a_damaged_xz_stream_changes_nothing() {
    let folder = Folder::new();
    let root = folder.0.join("cef");
    // Noise, which stays large when packed: the stream is long enough to damage in the middle.
    let mut seed = 1_u32;
    let library: Vec<u8> = (0..100_000)
        .flat_map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed.to_le_bytes()
        })
        .collect();
    let good = archive_with(CompressionMethod::XZ, &[("libcef.dll", &library)]);
    let (path, artifact) = bundle(&folder, "133.0.0", &good);
    cef::install(&path, &artifact, &OWN, &root).expect("installed");
    let kept = root.join("133.0.0").join("libcef.dll");
    assert_eq!(fs::read(&kept).expect("unpacked"), library);

    // Where the stream starts in the zip.
    let start = good
        .windows(6)
        .position(|it| it == b"\xfd7zXZ\0")
        .expect("xz");
    let mut flipped = good.clone();
    flipped[start + 200] ^= 1;
    // Cut off: the directory of the zip says that the entry ends in the middle of the stream.
    let mut cut = good.clone();
    let entry = good
        .windows(4)
        .position(|it| it == b"PK\x01\x02")
        .expect("its row");
    cut[entry + 20..entry + 24].copy_from_slice(&1000_u32.to_le_bytes());
    // A dictionary of 4 GiB, with the checksum of the block header made right again.
    let mut greedy = good.clone();
    let header = start + 12;
    let length = (usize::from(greedy[header]) + 1) * 4;
    assert_eq!(greedy[header + 2], 0x21, "LZMA2");
    greedy[header + 4] = 40;
    let checksum = crc32(&greedy[header..header + length - 4]);
    greedy[header + length - 4..header + length].copy_from_slice(&checksum.to_le_bytes());

    for (name, bytes) in [("flipped", flipped), ("cut", cut), ("greedy", greedy)] {
        let (path, artifact) = bundle(&folder, "133.0.0", &bytes);
        let refused = cef::install(&path, &artifact, &OWN, &root).expect_err(name);
        if name == "greedy" {
            let why = format!("{refused:?}");
            assert!(why.contains("mem_limit"), "{why}");
        }
        assert_eq!(names(&root), ["133.0.0"], "{name}");
        assert_eq!(fs::read(&kept).expect("still there"), library, "{name}");
    }
}

/// The checksum of an entry is checked too, not only that of an xz stream.
#[test]
fn a_changed_entry_is_refused() {
    let folder = Folder::new();
    let root = folder.0.join("cef");
    let mut bytes = archive(&[("libcef.dll", b"the browser")]);
    // The CRC-32 that the directory of the zip has for it.
    let entry = bytes
        .windows(4)
        .position(|it| it == b"PK\x01\x02")
        .expect("its row");
    bytes[entry + 16] ^= 1;
    let (path, artifact) = bundle(&folder, "133.0.0", &bytes);
    let refused = cef::install(&path, &artifact, &OWN, &root);
    assert!(refused.is_err(), "{refused:?}");
    assert!(names(&root).is_empty());
}

/// CRC-32 as xz and zip have it.
fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xedb8_8320 & 0_u32.wrapping_sub(crc & 1))
        })
    })
}

#[test]
fn an_archive_that_changed_since_the_download_is_refused() {
    let folder = Folder::new();
    let root = folder.0.join("cef");
    let good: &[(&str, &[u8])] = &[("libcef.dll", b"the browser")];
    let (path, artifact) = bundle(&folder, "133.0.0", &archive(good));
    fs::write(&path, archive(&[("libcef.dll", b"another")])).expect("written");
    let refused = cef::install(&path, &artifact, &OWN, &root);
    assert!(
        matches!(refused, Err(Error::DigestMismatch { .. })),
        "{refused:?}"
    );
    assert!(!root.exists());
}

#[test]
fn the_client_says_what_is_wrong_with_the_bundle() {
    let folder = Folder::new();
    assert_eq!(CefStatus::read(&folder.0), None);
    let text = "state = \"corrupt\"\nexpected = \"133.0.0\"\nfound = \"133.0.0\"\n\
                bad_file = \"libcef.dll\"\n";
    folder.file("cef-status.toml", text.as_bytes());
    let status = CefStatus::read(&folder.0).expect("a status");
    assert_eq!(status.state, CefState::Corrupt);
    assert_eq!(status.bad_file.as_deref(), Some("libcef.dll"));
    CefStatus::clear(&folder.0).expect("removed");
    CefStatus::clear(&folder.0).expect("nothing to remove");
    assert_eq!(CefStatus::read(&folder.0), None);
}
