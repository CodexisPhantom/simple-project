//! The client DLL goes into a mods folder and out again, and nothing else changes.
#![cfg(feature = "install")]

mod common;

use std::path::Path;

use common::{Folder, dll};
use semver::Version;
use sixm_layers::install::{beside, install, revert, uninstall};
use sixm_layers::{Download, Error, FileDigest, InstallPlan, ModsFolders};

struct Setup {
    tree: Folder,
    plan: InstallPlan,
}

impl Setup {
    /// A folder of the user where the layer has been, without a mods folder.
    fn new() -> Self {
        let tree = Folder::new();
        let install = tree.0.join("larp").join("mods");
        std::fs::create_dir(tree.0.join("larp")).expect("a folder");
        let folders = ModsFolders {
            folders: vec![install.clone()],
            install,
            client: Default::default(),
        };
        let plan = InstallPlan::new(&folders);
        Self { tree, plan }
    }

    fn download(&self, version: &str) -> Download {
        let bytes = dll("SixM", version);
        Download {
            path: self.tree.file(&format!("updates/{version}.dll"), &bytes),
            version: Version::parse(version).expect("a version"),
            sha256: FileDigest::of(&bytes),
        }
    }

    /// The names in the mods folder.
    fn names(&self) -> Vec<String> {
        let folder = self.plan.target.parent().expect("a folder");
        let entries = std::fs::read_dir(folder).expect("the mods folder");
        let names = entries.map(|it| it.expect("an entry").file_name());
        let mut names: Vec<_> = names.map(|it| it.into_string().expect("UTF-8")).collect();
        names.sort();
        names
    }
}

fn digest(path: &Path) -> FileDigest {
    FileDigest::of_file(path).expect("read")
}

#[test]
fn install_reinstall_rollback_uninstall() {
    let it = Setup::new();
    let (old, new) = (it.download("0.1.0"), it.download("0.2.0"));
    let installed = install(&it.plan, &old).expect("installed");
    assert_eq!(installed.path, it.plan.target);
    assert_eq!(it.names(), ["sixm-client.dll"]);

    install(&it.plan, &new).expect("installed");
    assert_eq!(it.names(), ["sixm-client.dll", "sixm-client.dll.old"]);
    assert_eq!(digest(&it.plan.target), new.sha256);
    assert_eq!(digest(&it.plan.backup), old.sha256);

    revert(&it.plan).expect("reverted");
    assert_eq!(it.names(), ["sixm-client.dll"]);
    assert_eq!(digest(&it.plan.target), old.sha256);

    install(&it.plan, &new).expect("installed");
    let removed = uninstall(&it.plan, &[]).expect("removed");
    assert_eq!(removed.removed, [it.plan.target, it.plan.backup]);
    assert!(removed.skipped.is_empty());
}

#[test]
fn hash_mismatch_leaves_target_untouched() {
    let it = Setup::new();
    let old = it.download("0.1.0");
    install(&it.plan, &old).expect("installed");
    let mut wrong = it.download("0.2.0");
    wrong.sha256 = FileDigest::of(b"something else");
    let error = install(&it.plan, &wrong).expect_err("not what the manifest names");
    assert!(matches!(error, Error::DigestMismatch { .. }), "{error}");
    assert_eq!(it.names(), ["sixm-client.dll"]);
    assert_eq!(digest(&it.plan.target), old.sha256);
}

#[test]
fn staged_file_swapped_after_verification_is_refused() {
    let it = Setup::new();
    let download = it.download("0.1.0");
    assert_eq!(digest(&download.path), download.sha256);
    std::fs::write(&download.path, dll("SixM", "6.6.6")).expect("written");
    let error = install(&it.plan, &download).expect_err("another file");
    assert!(matches!(error, Error::DigestMismatch { .. }), "{error}");
    assert_eq!(it.names(), [""; 0]);
}

#[test]
fn staged_name_is_not_a_loadable_extension() {
    let it = Setup::new();
    for file in [&it.plan.staged, &it.plan.backup] {
        let ending = file.extension().expect("an ending").to_ascii_lowercase();
        assert!(ending != "dll" && ending != "asi", "{file:?}");
    }
}

/// An install that was cut off leaves a part, and it may be anything by now.
#[test]
fn a_leftover_part_is_written_anew() {
    let it = Setup::new();
    it.tree.file("larp/mods/sixm-client.dll.part", b"half");
    let download = it.download("0.1.0");
    install(&it.plan, &download).expect("installed");
    assert_eq!(it.names(), ["sixm-client.dll"]);
    assert_eq!(digest(&it.plan.target), download.sha256);
}

#[cfg(unix)]
#[test]
fn a_link_in_the_place_of_the_part_is_not_followed() {
    let it = Setup::new();
    let other = it.tree.file("precious", b"precious");
    std::fs::create_dir(it.tree.0.join("larp/mods")).expect("a folder");
    std::os::unix::fs::symlink(&other, &it.plan.staged).expect("a link");
    install(&it.plan, &it.download("0.1.0")).expect("installed");
    assert_eq!(std::fs::read(&other).expect("read"), b"precious");
}

/// The layer keeps its data elsewhere, so nobody has made the folder it reads mods from.
#[test]
fn the_folders_above_the_mods_folder_are_made_too() {
    let it = Setup::new();
    std::fs::remove_dir(it.tree.0.join("larp")).expect("removed");
    assert_eq!(uninstall(&it.plan, &[]).expect("nothing"), <_>::default());
    install(&it.plan, &it.download("0.1.0")).expect("installed");
    assert_eq!(it.names(), ["sixm-client.dll"]);
}

#[test]
fn only_a_client_of_sixm_is_taken_from_beside_the_launcher() {
    let tree = Folder::new();
    let launcher = tree.0.join("sixm-launcher.exe");
    assert_eq!(beside(&launcher), None);
    tree.file("sixm-client.dll", &dll("Other", "0.3.0"));
    assert_eq!(beside(&launcher), None);
    let renamed = tree.file("sixm-client.dll", &dll("SixM", "0.1.0"));
    assert_eq!(beside(&launcher).map(|it| it.path), Some(renamed));
    // What cargo has just built comes before a copy of an older build.
    let built = tree.file("sixm_client.dll", &dll("SixM", "0.2.0"));
    assert_eq!(beside(&launcher).map(|it| it.path), Some(built));
}

#[test]
fn world_writable_install_folder_is_refused() {
    let it = Setup::new();
    let folder = it.plan.target.parent().expect("a folder");
    std::fs::create_dir(folder).expect("a folder");
    let_everybody_write(folder);
    let error = install(&it.plan, &it.download("0.1.0")).expect_err("others can write");
    assert!(
        matches!(&error, Error::SharedFolder(path) if path == folder),
        "{error}"
    );
    assert_eq!(it.names(), [""; 0]);
}

#[cfg(unix)]
fn let_everybody_write(folder: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let everything = std::fs::Permissions::from_mode(0o777);
    std::fs::set_permissions(folder, everything).expect("changed");
}

#[cfg(windows)]
fn let_everybody_write(folder: &Path) {
    let mut icacls = std::process::Command::new("icacls");
    // The account of everybody, by its number: its name depends on the language.
    icacls.arg(folder).args(["/grant", "*S-1-1-0:(OI)(CI)M"]);
    assert!(icacls.status().expect("icacls runs").success());
}

/// As a game that runs has it: others may read the file, and not replace it.
#[cfg(windows)]
#[test]
fn locked_target_retries_then_reports() {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    let it = Setup::new();
    let old = it.download("0.1.0");
    install(&it.plan, &old).expect("installed");
    let mut options = std::fs::OpenOptions::new();
    let options = options.read(true).share_mode(FILE_SHARE_READ);
    let open = options.open(&it.plan.target).expect("open");
    let started = std::time::Instant::now();
    let error = install(&it.plan, &it.download("0.2.0")).expect_err("it is open");
    assert!(started.elapsed().as_millis() >= 750, "{started:?}");
    let Error::File { path, source } = error else {
        panic!("{error}");
    };
    assert_eq!(path, it.plan.target);
    assert!(source.raw_os_error().is_some(), "{source}");
    assert_eq!(it.names(), ["sixm-client.dll"]);
    assert_eq!(digest(&it.plan.target), old.sha256);
    // It works once the game is closed.
    drop(open);
    install(&it.plan, &it.download("0.2.0")).expect("installed");
}

#[test]
fn uninstall_keeps_files_that_are_not_ours() {
    let it = Setup::new();
    let foreign = dll("Other", "0.1.0");
    let target = it.plan.target.clone();
    let ours = it
        .tree
        .file("larp/mods/SixM-Client.dll.old", &dll("SixM", "0.1.0"));
    it.tree.file("larp/mods/other.dll", &dll("SixM", "0.1.0"));
    it.tree.file("larp/mods/sixm-client.dll", &foreign);
    let result = uninstall(&it.plan, &[]).expect("done");
    assert_eq!(result.removed, [ours]);
    assert_eq!(result.skipped, std::slice::from_ref(&target));
    assert_eq!(it.names(), ["other.dll", "sixm-client.dll"]);
    // The launcher knows that it installed this one.
    let result = uninstall(&it.plan, &[FileDigest::of(&foreign)]).expect("done");
    assert_eq!(result.removed, std::slice::from_ref(&target));
    assert_eq!(it.names(), ["other.dll"]);
}
