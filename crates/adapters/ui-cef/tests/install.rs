//! The check of the bundle against what the launcher's side of it writes and reads.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use semver::Version;
use sixm_layers::FileDigest;
use sixm_layers::cef::{self, CefState, CefStatus};
use sixm_layers::manifest::Artifact;
use sixm_ui_cef::wire::PROTOCOL;
use sixm_ui_cef::{Error, check_install, oldest_version, report_mismatch};

const LIBRARY: &str = if cfg!(target_os = "linux") {
    "libcef.so"
} else {
    "libcef.dll"
};
const HELPER: &str = if cfg!(target_os = "linux") {
    "sixm-ui-helper"
} else {
    "sixm-ui-helper.exe"
};
const FILES: [(&str, &str); 4] = [
    (LIBRARY, "the library"),
    (HELPER, "the helper"),
    // On Windows what the helper loads. The bundle of Linux has no such file, and may have any other.
    ("sixm-ui-helper.dll", "what the helper loads"),
    ("locales/en-US.pak", "the words"),
];

struct Folder(PathBuf);

fn oldest() -> String {
    oldest_version().to_string()
}

impl Folder {
    /// A folder of SixM with a bundle that the launcher's own code installed.
    fn installed(test: &str) -> Self {
        let folder = Self::empty(test);
        folder.install(&oldest());
        folder
    }

    fn empty(test: &str) -> Self {
        let name = format!("sixm-ui-cef-{}-{test}", std::process::id());
        let folder = Self(std::env::temp_dir().join(name));
        let _ = fs::remove_dir_all(&folder.0);
        fs::create_dir_all(&folder.0).unwrap();
        folder
    }

    fn install(&self, version: &str) {
        let archive = self.0.join("cef.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        for (name, content) in FILES {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(content.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let bytes = fs::read(&archive).unwrap();
        let artifact = Artifact {
            version: Version::parse(version).unwrap(),
            file: "cef.zip".to_owned(),
            sha256: FileDigest::of(&bytes),
            size: bytes.len() as u64,
            min_layer: None,
            tested_layers: Vec::new(),
        };
        let build = Version::new(0, 1, 0);
        cef::install(&archive, &artifact, &build, &self.0.join("cef")).unwrap();
        fs::remove_file(&archive).unwrap();
    }

    fn bundle(&self) -> PathBuf {
        self.0.join("cef").join(oldest())
    }

    /// The check refuses, and the launcher reads why.
    fn refused(&self) -> CefStatus {
        assert!(matches!(check_install(&self.0), Err(Error::Install(_))));
        let names: Vec<_> = fs::read_dir(&self.0)
            .unwrap()
            .map(|it| it.unwrap().file_name().into_string().unwrap())
            .filter(|it| it != "cef")
            .collect();
        assert_eq!(names, ["cef-status.toml"], "written in one step");
        CefStatus::read(&self.0).expect("a status the launcher understands")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn status(state: CefState, found: &str, bad_file: Option<&str>) -> CefStatus {
    CefStatus {
        state,
        expected: oldest(),
        found: found.to_owned(),
        bad_file: bad_file.map(str::to_owned),
    }
}

#[test]
fn what_the_launcher_installed_is_used_by_its_full_path() {
    let folder = Folder::installed("whole");
    fs::write(folder.0.join("cef-status.toml"), "state = \"missing\"\n").unwrap();
    let info = check_install(&folder.0).unwrap();
    assert_eq!(info.version, oldest());
    assert!(info.library_path.is_absolute() && info.library_path.starts_with(folder.bundle()));
    assert!(info.library_path.ends_with(LIBRARY));
    assert_eq!(info.helper_path, folder.bundle().join(HELPER));
    assert_eq!(CefStatus::read(&folder.0), None, "nothing to repair");
}

#[test]
fn a_helper_of_another_protocol_asks_for_a_repair() {
    let folder = Folder::empty("repair");
    let installed = format!("{}+{}", oldest(), PROTOCOL - 1);
    report_mismatch(&folder.0, &installed);
    let told = CefStatus::read(&folder.0).expect("a status the launcher understands");
    let expected = CefStatus {
        expected: format!("{}+{PROTOCOL}", oldest()),
        ..status(CefState::Mismatch, &installed, None)
    };
    assert_eq!(told, expected);
}

/// The client starts all the same: only a page finds out, and fails.
#[cfg(windows)]
#[test]
fn without_a_bundle_a_page_fails_and_the_launcher_is_told() {
    use std::sync::Arc;
    use std::time::Duration;

    use sixm_telemetry::VirtualClock;
    use sixm_ui::{PageId, UiBackend as _, UiConfig, UiEvent};
    use sixm_ui_cef::launch::BundleLauncher;
    use sixm_ui_cef::{CefBackend, Files};

    struct NoFiles;
    impl Files for NoFiles {
        fn read(&self, _: &str, _: &str) -> Option<Vec<u8>> {
            None
        }
    }

    let folder = Folder::empty("no-bundle");
    let launcher = Arc::new(BundleLauncher::new(folder.0.clone()));
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut backend = CefBackend::new(launcher, Arc::new(NoFiles), || Some(0), clock);
    backend.start(&UiConfig::default(), None).unwrap();
    let mut events = Vec::new();
    for _ in 0..5_000 {
        backend.drain_events(&mut events).unwrap();
        if !events.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(matches!(
        events[..],
        [UiEvent::PageFailed {
            page: PageId::HOST,
            ..
        }]
    ));
    let told = CefStatus::read(&folder.0).expect("a status the launcher understands");
    assert_eq!(told, status(CefState::Missing, "", None));
}

#[test]
fn a_bundle_without_its_receipt_is_missing() {
    let folder = Folder::installed("receipt");
    fs::remove_file(folder.bundle().join("version.txt")).unwrap();
    assert_eq!(folder.refused(), status(CefState::Missing, "", None));
}

#[test]
fn a_bundle_of_another_version_does_not_match() {
    let folder = Folder::installed("version");
    edit(&folder.bundle(), |receipt| {
        receipt.replace(&format!("cef-version {}", oldest()), "cef-version 1.0.0")
    });
    assert_eq!(folder.refused(), status(CefState::Mismatch, "1.0.0", None));
}

#[test]
fn a_bundle_without_the_helper_is_missing_one() {
    let folder = Folder::installed("helper");
    fs::remove_file(folder.bundle().join(HELPER)).unwrap();
    assert_eq!(folder.refused(), status(CefState::Missing, &oldest(), None));
}

#[test]
fn a_bundle_that_would_update_itself_is_not_used() {
    let folder = Folder::installed("installer");
    fs::write(folder.bundle().join("installer.json"), "{}").unwrap();
    let expected = status(CefState::Corrupt, &oldest(), Some("installer.json"));
    assert_eq!(folder.refused(), expected);
}

#[test]
fn a_changed_file_is_named() {
    let folder = Folder::installed("changed");
    fs::write(folder.bundle().join("locales/en-US.pak"), "other words").unwrap();
    let expected = status(CefState::Corrupt, &oldest(), Some("locales/en-US.pak"));
    assert_eq!(folder.refused(), expected);
}

#[test]
fn a_receipt_that_does_not_cover_what_runs_is_not_believed() {
    let folder = Folder::installed("unlisted");
    edit(&folder.bundle(), |receipt| {
        let lines = receipt
            .lines()
            .filter(|it| !it.ends_with(&format!(" {LIBRARY}")));
        lines.map(|it| format!("{it}\n")).collect()
    });
    let expected = status(CefState::Corrupt, &oldest(), Some(LIBRARY));
    assert_eq!(folder.refused(), expected);
}

#[test]
fn a_receipt_may_not_lead_out_of_the_bundle() {
    let folder = Folder::installed("outside");
    edit(&folder.bundle(), |receipt| {
        receipt.replace(" locales/en-US.pak", " ../../outside")
    });
    let expected = status(CefState::Corrupt, &oldest(), Some("version.txt"));
    assert_eq!(folder.refused(), expected);
}

#[test]
fn a_newer_bundle_is_taken_without_a_new_client() {
    let folder = Folder::installed("newer");
    let mut newer = oldest_version();
    newer.patch += 2;
    let newer = format!("{newer}-sixm.1");
    folder.install(&newer);
    // What the launcher was in the middle of.
    fs::create_dir_all(folder.0.join("cef/999.0.0.part")).unwrap();
    assert_eq!(check_install(&folder.0).unwrap().version, newer);
}

/// `+3` is what the client and the helper say to each other (ui.md §8).
#[test]
fn of_two_bundles_of_one_cef_the_later_protocol_is_taken() {
    let folder = Folder::empty("protocol");
    let later = format!("{}+10", oldest_version());
    folder.install(&later);
    folder.install(&format!("{}+9", oldest_version()));
    assert_eq!(check_install(&folder.0).unwrap().version, later);
}

#[test]
fn an_older_bundle_is_not_enough() {
    let folder = Folder::empty("older");
    folder.install("100.0.0");
    let expected = status(CefState::Mismatch, "100.0.0", None);
    assert_eq!(folder.refused(), expected);
}

#[test]
fn no_bundle_at_all_is_missing() {
    let folder = Folder::empty("none");
    assert_eq!(folder.refused(), status(CefState::Missing, "", None));
}

fn edit(bundle: &Path, change: impl FnOnce(String) -> String) {
    let path = bundle.join("version.txt");
    let receipt = fs::read_to_string(&path).unwrap();
    fs::write(&path, change(receipt)).unwrap();
}
