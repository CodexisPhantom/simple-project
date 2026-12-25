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

/// Both layers that run through Proton, laid out as their packages for Linux are: told apart, and
/// started by their own scripts. The script is a stand-in that writes down what it got.
#[cfg(all(unix, feature = "install"))]
#[test]
fn the_linux_packages_of_both_layers_are_started_by_their_scripts() {
    use std::fs;

    use sixm_layers::process::STARTED_VARIABLE;
    use sixm_layers::profile::linux_profile;
    use sixm_layers::proton;
    use sixm_layers::start::{LAUNCH_VARIABLE, Start};

    let script = r#"here=$(cd "$(dirname "$0")/.." && pwd -P)
if [ "$1" = --print-env ]; then
  echo "PROTONPATH=$here/../proton"; echo "WINEPREFIX=$here/../prefix"; exit 0
fi
{ printf '%s\n' "$@"; pwd -P; env; } > "$here/../record"
"#;
    for (id, script_file, markers) in [
        (
            LayerId::Clancy,
            "linux/run.sh",
            ["bin/clancy.exe", "README-LINUX.md"],
        ),
        (
            LayerId::VictoryBogdy,
            "linux/play.sh",
            ["victory-amd.exe", "scripts/settings.schema.json"],
        ),
    ] {
        let tree = Folder::new();
        let base = fs::canonicalize(&tree.0).expect("a folder");
        let root = base.join("layer");
        for marker in markers {
            tree.file(&format!("layer/{marker}"), b"");
        }
        tree.file(&format!("layer/{script_file}"), script.as_bytes());
        let game = tree.file("the game/game_scarlett_master.exe", b"");
        for file in [
            "proton/proton",
            "tools/umu-run",
            "prefix/drive_c/users/steamuser/x",
        ] {
            tree.file(file, b"");
        }
        let mut env = Environment::new("", '/');
        let path = format!("{}:/usr/bin:/bin", base.join("tools").display());
        env.variables.insert("PATH".to_owned(), path);

        let found = detect(&root, &env);
        assert!(
            matches!(&found, Detection::Identified { id: it, .. } if *it == id),
            "{found:?}"
        );
        let profile = linux_profile(id);
        let folders = resolve_folders(profile, &root, &env).expect("no prefix is needed");
        assert_eq!(folders.install, root.join("mods"), "{id}");
        let data = proton::data_dir(profile, &root, &game, &env).expect("a prefix");
        assert!(data.ends_with("drive_c/users/steamuser/AppData/Local/SixM"));

        let start = Start::new(profile, &root, &game, &env).expect("a start");
        let command = start.prepare(&data.join("status.json"), &data.join("launch.json"));
        let ran = command.expect("a command").status().expect("bash");
        assert!(ran.success(), "{id}");
        let record = fs::read_to_string(base.join("record")).expect("a record");
        let lines: Vec<&str> = record.lines().collect();
        let given = match id {
            LayerId::Clancy => vec!["--no-tail".into(), game.display().to_string()],
            _ => vec![game.parent().expect("a folder").display().to_string()],
        };
        assert_eq!(lines[..given.len()], given, "{id}");
        assert_eq!(lines[given.len()], root.display().to_string(), "{id}");
        let launcher = format!("{STARTED_VARIABLE}={}", std::process::id());
        assert!(lines.contains(&launcher.as_str()), "{id}");
        let launch = format!("{LAUNCH_VARIABLE}=");
        assert!(!lines.iter().any(|it| it.starts_with(&launch)), "{id}");
    }
}
