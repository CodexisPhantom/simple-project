//! A layer on Linux, as far as it can be told without the computer that has one (launcher.md §12):
//! the release folder, and what a given Proton prefix holds. Both are made up here.

mod common;

use common::{Folder, dll};
use sixm_layers::detect::{detect, is_linux_release};
use sixm_layers::locate::prefix_path;
use sixm_layers::profile::profile;
use sixm_layers::{Detection, Environment, LayerId, resolve_folders, shadow, status};

#[test]
fn the_linux_release_of_a_layer_is_told_from_the_windows_one() {
    let tree = Folder::new();
    for file in ["bin/larp.exe", "controls.example.ini", "LICENSE.txt"] {
        tree.file(file, b"made up");
    }
    assert!(!is_linux_release(&tree.0));
    tree.file("README-LINUX.txt", b"made up");
    assert!(!is_linux_release(&tree.0), "no scripts");
    tree.file("linux/run.sh", b"made up");
    assert!(is_linux_release(&tree.0));
    let found = detect(&tree.0, &Environment::new("", '/'));
    assert!(
        matches!(
            found,
            Detection::Identified {
                id: LayerId::Larp,
                ..
            }
        ),
        "{found:?}"
    );
}

#[test]
fn the_linux_releases_of_clancy_and_victory_bogdy_are_told_too() {
    for files in [
        ["README-LINUX.md", "linux/run.sh"],
        ["README.md", "linux/play.sh"],
    ] {
        let tree = Folder::new();
        for file in files {
            tree.file(file, b"made up");
        }
        assert!(is_linux_release(&tree.0), "{files:?}");
    }
}

#[test]
fn the_mods_folders_and_the_status_file_are_found_inside_a_prefix() {
    let tree = Folder::new();
    let (root, prefix) = (tree.0.join("Larp"), tree.0.join("pfx"));
    let inside = Environment::new("", '/')
        .in_prefix(&prefix, "someone")
        .expect("a user");
    let folders = resolve_folders(profile(LayerId::Larp), &root, &inside).expect("resolved");

    // A copy that a player put beside the layer long ago wins over the installed one.
    let local = "pfx/drive_c/users/someone/AppData/Local";
    let installed = tree.file(
        &format!("{local}/larp/mods/sixm-client.dll"),
        &dll("SixM", "0.2.0"),
    );
    let stale = tree.file("Larp/mods/sixm-client.dll", &dll("SixM", "0.1.0"));
    let copies = shadow::scan(&folders, &[]).expect("readable folders");
    let found: Vec<_> = copies.iter().map(|it| (&it.path, it.wins)).collect();
    assert_eq!(found, [(&stale, true), (&installed, false)]);

    let written = include_bytes!("fixtures/status.json");
    tree.file(&format!("{local}/SixM/status/sixm-client.json"), written);
    let path = r"C:\users\someone\AppData\Local\SixM\status\sixm-client.json";
    let path = prefix_path(&prefix, path).expect("on C:");
    assert!(status::read(&path).expect("readable").is_some());
}
