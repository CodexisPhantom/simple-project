//! Copies of the client in the mods folders: which one runs, and which may be removed.

mod common;

use std::path::PathBuf;

use common::{Folder, dll};
use semver::Version;
use sixm_layers::profile::profile;
use sixm_layers::shadow::{Shadowing, blocking, scan};
use sixm_layers::{Environment, Error, FileDigest, LayerId, ModsFolders, resolve_folders};

const FOLDERS: [&str; 3] = ["root", "exe", "user"];

fn folders(tree: &Folder) -> ModsFolders {
    ModsFolders {
        folders: FOLDERS.map(|it| tree.0.join(it)).to_vec(),
        install: tree.0.join("user"),
        client: Default::default(),
    }
}

fn found(tree: &Folder) -> Vec<Shadowing> {
    scan(&folders(tree), &[]).expect("readable folders")
}

/// The path, whether it wins, and whether it is ours.
fn facts(copies: &[Shadowing]) -> Vec<(&PathBuf, bool, bool)> {
    let facts = copies.iter().map(|it| (&it.path, it.wins, it.is_ours));
    facts.collect()
}

#[test]
fn copies_in_three_folders_report_loader_order() {
    let tree = Folder::new();
    let old = tree.file("root/sixm-client.dll", &dll("SixM", "0.0.9"));
    // Windows does not tell the two names apart, and neither does the loader.
    let second = tree.file("exe/SixM-Client.DLL", &dll("SixM", "0.1.0"));
    let installed = tree.file("user/sixm-client.dll", &dll("SixM", "0.1.0"));
    let copies = found(&tree);
    let expected = [
        (&old, true, true),
        (&second, false, true),
        (&installed, false, true),
    ];
    assert_eq!(facts(&copies), expected);
    assert_eq!(copies[0].version, Some(Version::new(0, 0, 9)));
    let folders = folders(&tree);
    assert_eq!(blocking(&copies, &folders), Some(&copies[0]));
    // Without them the installed one runs.
    std::fs::remove_file(old).expect("removed");
    std::fs::remove_file(second).expect("removed");
    let copies = found(&tree);
    assert_eq!(facts(&copies), [(&installed, true, true)]);
    assert_eq!(blocking(&copies, &folders), None);
}

/// An old copy in every folder a current layer reads is found, and the one that would run instead
/// of the installed one stops the start.
#[test]
fn a_stale_copy_is_found_in_the_folders_of_the_current_layers() {
    for (id, stale, stops) in [
        (LayerId::Clancy, "layer/mods", true),
        (LayerId::Clancy, "layer/bin/mods", true),
        // Ours is read first here, so what lies beside the program never runs.
        (LayerId::VictoryBogdy, "layer/mods", false),
        (LayerId::Kelvaroq, "local/Kelvaroq/mods", true),
        // Its program is in the root, so it reads a folder beside its own as well.
        (LayerId::LarpMoreBetter, "mods", true),
        (LayerId::LarpMoreBetter, "layer/mods", true),
    ] {
        let tree = Folder::new();
        let env = Environment::new(tree.0.join("local"), std::path::MAIN_SEPARATOR);
        let folders = resolve_folders(profile(id), &tree.0.join("layer"), &env);
        let folders = folders.expect("folders");
        let name = match folders.install.ends_with(stale) {
            // In the folder ours goes into, only another name can be in its way.
            true => "sixm-client (1).dll",
            false => "sixm-client.dll",
        };
        let old = tree.file(&format!("{stale}/{name}"), &dll("SixM", "0.0.9"));
        std::fs::create_dir_all(&folders.install).expect("folders");
        std::fs::write(
            folders.install.join("sixm-client.dll"),
            dll("SixM", "0.1.0"),
        )
        .expect("written");
        let copies = scan(&folders, &[]).expect("readable folders");
        assert!(copies.iter().any(|it| it.path == old), "{id} {stale}");
        let blocks = blocking(&copies, &folders).map(|it| &it.path);
        assert_eq!(blocks, stops.then_some(&old), "{id} {stale}");
    }
}

#[test]
fn renamed_copy_is_not_matched_by_name() {
    let tree = Folder::new();
    let foreign = tree.file("root/sixm-client (1).dll", b"the mod of somebody else");
    assert_eq!(found(&tree), []);
    std::fs::remove_file(foreign).expect("removed");
    // It says what it is, and the loader takes it first: a blank comes before a dot.
    let renamed = tree.file("user/sixm-client (1).dll", &dll("SixM", "0.0.9"));
    let installed = tree.file("user/sixm-client.dll", &dll("SixM", "0.1.0"));
    let copies = found(&tree);
    let expected = [(&renamed, true, true), (&installed, false, true)];
    assert_eq!(facts(&copies), expected);
    let blocks = blocking(&copies, &folders(&tree)).expect("it runs first");
    assert_eq!(blocks.path, renamed);
}

#[test]
fn later_folder_copy_is_a_warning() {
    let tree = Folder::new();
    let first = tree.file("exe/sixm-client.dll", &dll("SixM", "0.1.0"));
    let later = tree.file("user/sixm-client.dll", &dll("SixM", "0.0.9"));
    let mut folders = folders(&tree);
    folders.install = tree.0.join("exe");
    let copies = scan(&folders, &[]).expect("readable folders");
    let expected = [(&first, true, true), (&later, false, true)];
    assert_eq!(facts(&copies), expected);
    assert_eq!(blocking(&copies, &folders), None);
}

#[test]
fn empty_folders_scan_clean() {
    let tree = Folder::new();
    std::fs::create_dir_all(tree.0.join("root/sixm-client.dll")).expect("a folder");
    tree.file("exe/other.dll", &dll("Other", "1.0.0"));
    tree.file("exe/sixm-client.dll.part", &dll("SixM", "0.1.0"));
    // There is no folder of the user.
    assert_eq!(found(&tree), []);
}

#[test]
fn scan_ignores_files_that_are_not_ours() {
    let tree = Folder::new();
    let foreign = tree.file("root/sixm-client.dll", &dll("Other", "0.1.0"));
    let copies = found(&tree);
    // It has the name, so it runs, but nobody may remove it.
    assert_eq!(facts(&copies), [(&foreign, true, false)]);
    assert_eq!(copies[0].version, None);
    assert!(blocking(&copies, &folders(&tree)).is_some());
    let installed = [FileDigest::of_file(&foreign).expect("read")];
    let copies = scan(&folders(&tree), &installed).expect("readable folders");
    assert_eq!(facts(&copies), [(&foreign, true, true)]);
}

#[test]
fn a_folder_that_occurs_twice_is_read_once() {
    let tree = Folder::new();
    tree.file("root/sixm-client.dll", &dll("SixM", "0.1.0"));
    let mut folders = folders(&tree);
    folders.folders[1] = folders.folders[0].clone();
    assert_eq!(scan(&folders, &[]).expect("readable folders").len(), 1);
}

#[test]
fn a_folder_that_cannot_be_read_is_an_error() {
    let tree = Folder::new();
    tree.file("root", b"a file");
    let error = scan(&folders(&tree), &[]).expect_err("it may hide a copy");
    assert!(matches!(error, Error::ModsFolder { path, .. } if path.ends_with("root")));
}
