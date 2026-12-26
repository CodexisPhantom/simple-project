use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use super::*;
use crate::locate::exe_candidates;
use crate::profile::profile;

const TITLE: u32 = 0x7952_987A;

/// A folder of its own for one test.
fn folder(name: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let id = (std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let folder = std::env::temp_dir().join(format!("sixm-saves-{name}-{}-{}", id.0, id.1));
    // Windows gives the number of a process that is gone to another one.
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).expect("a folder");
    fs::canonicalize(&folder).expect("there")
}

fn write(file: &Path, text: &str) {
    fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
    fs::write(file, text).expect("a file");
}

fn read(file: &Path) -> String {
    fs::read_to_string(file).expect("a file")
}

/// The saves of our game and of another one, below `root`, and the store of the copies.
fn saves(name: &str) -> (Saves, PathBuf, PathBuf) {
    let root = folder(name);
    let saves = Saves {
        layer: LayerId::Clancy,
        title: TITLE,
        folder: root.join("data/7952987A/saves"),
    };
    write(&saves.folder.join("u/slot/v1/0"), "first");
    let other = root.join("data/00000001/saves/theirs");
    write(&other, "theirs");
    (saves, root.join("kept"), other)
}

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

fn taken(saves: &Saves, store: &Path, seconds: u64) -> Option<Copied> {
    copy(saves, store, at(seconds)).expect("no trouble")
}

#[test]
fn nothing_there_is_nothing_to_copy() {
    let (mut saves, store, _) = saves("empty");
    saves.folder = saves.folder.with_file_name("none yet");
    assert_eq!(taken(&saves, &store, 1), None);
    fs::create_dir_all(saves.folder.join("u")).expect("folders");
    assert_eq!(taken(&saves, &store, 2), None);
    assert_eq!(copies(&store, LayerId::Clancy), []);
}

#[test]
fn a_copy_is_made_when_something_changed() {
    let (saves, store, _) = saves("changed");
    let first = taken(&saves, &store, 100).expect("a copy");
    assert_eq!(first.when(), "1970-01-01 00:01 UTC");
    assert_eq!(first.record.folder, saves.folder);
    assert_eq!(first.record.title, TITLE);
    assert_eq!(taken(&saves, &store, 200), None);
    write(&saves.folder.join("u/slot/v2/0"), "second");
    let second = taken(&saves, &store, 300).expect("a copy");
    assert_eq!(copies(&store, LayerId::Clancy), [second.clone(), first]);
    let kept = store.join("clancy").join(&second.name).join("saves");
    assert_eq!(read(&kept.join("u/slot/v1/0")), "first");
    assert_eq!(read(&kept.join("u/slot/v2/0")), "second");
    assert_eq!(copies(&store, LayerId::Kelvaroq), []);
}

#[test]
fn the_oldest_copies_go() {
    let (saves, store, _) = saves("kept");
    for n in 0..13 {
        write(&saves.folder.join("u/slot/v1/0"), &n.to_string());
        taken(&saves, &store, 100 + n).expect("a copy");
    }
    let kept = copies(&store, LayerId::Clancy);
    let made: Vec<i64> = kept.iter().map(|it| it.record.made).collect();
    assert_eq!(made, (103..113).rev().collect::<Vec<_>>());
    let folders = fs::read_dir(store.join("clancy")).expect("the store");
    assert_eq!(folders.count(), KEPT);
}

#[test]
fn a_copy_without_its_record_is_not_one() {
    let (saves, store, _) = saves("half");
    write(&store.join("clancy/5/saves/u"), "half");
    write(&store.join("clancy/6.part/saves/u"), "half");
    assert_eq!(copies(&store, LayerId::Clancy), []);
    taken(&saves, &store, 100).expect("a copy");
    assert!(!store.join("clancy/6.part").exists());
}

#[test]
fn saves_that_change_meanwhile_are_copied_again_and_then_given_up() {
    let (saves, store, _) = saves("busy");
    let file = saves.folder.join("u/slot/v1/0");
    let written = AtomicU32::new(0);
    let busy = |times: u32| {
        let n = written.fetch_add(1, Ordering::Relaxed);
        if n < times {
            fs::write(&file, format!("written {n}")).expect("a file");
        }
    };
    let failed = make(&saves, &store, at(1), "", &|| busy(u32::MAX));
    assert!(matches!(failed, Err(Error::SavesChanged(_))), "{failed:?}");
    assert_eq!(fs::read_dir(store.join("clancy")).expect("made").count(), 0);

    written.store(0, Ordering::Relaxed);
    let copied = make(&saves, &store, at(2), "", &|| busy(1)).expect("the second time");
    let kept = store.join("clancy").join(copied.expect("a copy").name);
    assert_eq!(read(&kept.join("saves/u/slot/v1/0")), "written 0");
}

#[test]
fn putting_back_copies_what_is_there_and_leaves_the_other_games() {
    let (saves, store, other) = saves("back");
    let first = taken(&saves, &store, 100).expect("a copy");
    fs::write(saves.folder.join("u/slot/v1/0"), "ruined").expect("a file");
    write(&saves.folder.join("u/slot/v2/0"), "newer");

    put_back(&store, &first, at(200)).expect("put back");
    assert_eq!(read(&saves.folder.join("u/slot/v1/0")), "first");
    assert!(!saves.folder.join("u/slot/v2").exists());
    assert_eq!(read(&other), "theirs");
    let beside = fs::read_dir(saves.folder.parent().expect("a folder")).expect("there");
    assert_eq!(beside.count(), 1);
    // What was there is a copy of its own now.
    let present = &copies(&store, LayerId::Clancy)[0];
    let kept = store.join("clancy").join(&present.name).join("saves");
    assert_eq!(read(&kept.join("u/slot/v1/0")), "ruined");
    assert_eq!(read(&kept.join("u/slot/v2/0")), "newer");

    // Into a folder that is gone.
    fs::remove_dir_all(saves.folder.parent().expect("a folder")).expect("gone");
    fs::create_dir_all(saves.folder.parent().expect("a folder")).expect("folders");
    put_back(&store, &first, at(300)).expect("put back");
    assert_eq!(read(&saves.folder.join("u/slot/v1/0")), "first");
}

#[test]
fn the_oldest_copy_can_still_be_put_back_when_the_store_is_full() {
    let (saves, store, _) = saves("oldest");
    for n in 0..10 {
        write(&saves.folder.join("u/slot/v1/0"), &n.to_string());
        taken(&saves, &store, 100 + n).expect("a copy");
    }
    let oldest = copies(&store, LayerId::Clancy).pop().expect("ten");
    write(&saves.folder.join("u/slot/v1/0"), "now");
    put_back(&store, &oldest, at(200)).expect("put back");
    assert_eq!(read(&saves.folder.join("u/slot/v1/0")), "0");
}

#[test]
fn a_copy_that_changed_is_not_put_back() {
    let (saves, store, _) = saves("spoilt");
    let first = taken(&saves, &store, 100).expect("a copy");
    let kept = store.join("clancy").join(&first.name);
    fs::write(kept.join("saves/u/slot/v1/0"), "other").expect("a file");
    assert!(put_back(&store, &first, at(200)).is_err());
    assert_eq!(read(&saves.folder.join("u/slot/v1/0")), "first");
}

#[test]
fn saves_that_a_launcher_left_beside_their_folder_come_back() {
    let (saves, store, _) = saves("ended");
    fs::rename(&saves.folder, saves.folder.with_file_name("saves.sixm-old")).expect("moved");
    taken(&saves, &store, 100).expect("a copy");
    assert_eq!(read(&saves.folder.join("u/slot/v1/0")), "first");
}

#[cfg(unix)]
#[test]
fn links_in_the_saves_are_not_followed_and_one_to_them_is() {
    use std::os::unix::fs::symlink;

    let (saves, store, other) = saves("links");
    let root = saves
        .folder
        .ancestors()
        .nth(3)
        .expect("the root")
        .to_owned();
    let theirs = other.parent().expect("a folder");
    symlink(theirs, saves.folder.join("out")).expect("a link");
    let first = taken(&saves, &store, 100).expect("a copy");
    let kept = store.join("clancy").join(&first.name).join("saves");
    assert!(!kept.join("out").exists());
    let refused = put_back(&store, &first, at(200));
    assert!(matches!(refused, Err(Error::SavesLink(_))), "{refused:?}");
    assert_eq!(read(&other), "theirs");
    fs::remove_file(saves.folder.join("out")).expect("gone");

    // The player has moved the folder and left a link.
    let moved = root.join("moved");
    fs::rename(&saves.folder, &moved).expect("moved");
    symlink(&moved, &saves.folder).expect("a link");
    fs::write(moved.join("u/slot/v1/0"), "moved").expect("a file");
    put_back(&store, &first, at(300)).expect("put back");
    assert!(saves.folder.is_symlink());
    assert_eq!(read(&moved.join("u/slot/v1/0")), "first");
}

/// The environment of a player, with these variables.
fn environment(root: &Path, variables: &[(&str, &Path)]) -> Environment {
    let mut env = Environment::new(root.join("local"), std::path::MAIN_SEPARATOR);
    for (name, value) in variables {
        let value = value.display().to_string();
        env.variables.insert((*name).to_owned(), value);
    }
    env
}

/// A layer with its program, and a game that says its title id. Returns the layer and the game.
fn layer(id: LayerId, root: &Path) -> (PathBuf, PathBuf) {
    let layer = root.join("layer");
    write(&exe_candidates(profile(id), &layer)[0], "");
    let manifest = "<Game><Identity/><TitleId> 7952987a </TitleId></Game>";
    write(&root.join("game/MicrosoftGame.config"), manifest);
    (layer, root.join("game/game.exe"))
}

fn found(id: LayerId, layer: &Path, game: &Path, env: &Environment) -> PathBuf {
    let saves = find(profile(id), layer, game, env).expect("no trouble");
    let saves = saves.expect("a known layer");
    assert_eq!((saves.layer, saves.title), (id, TITLE));
    saves.folder
}

#[test]
fn the_folder_is_the_one_the_start_hands_over() {
    let root = folder("find");
    let env = environment(&root, &[]);
    let (clancy, game) = layer(LayerId::Clancy, &root);
    let id = LayerId::Clancy;
    let saves = |data: &Path| data.join("7952987A").join("saves");
    assert_eq!(found(id, &clancy, &game, &env), saves(&clancy.join("data")));
    // Moved in the launcher of the layer.
    write(&clancy.join("launcher.ini"), "data_dir = elsewhere\n");
    assert_eq!(
        found(id, &clancy, &game, &env),
        saves(&clancy.join("elsewhere"))
    );
    // The player's own variable wins.
    let own = environment(&root, &[("CLANCY_DATA_DIR", &root.join("mine"))]);
    assert_eq!(found(id, &clancy, &game, &own), saves(&root.join("mine")));

    let id = LayerId::Kelvaroq;
    let (kelvaroq, game) = layer(id, &root);
    let data = root.join("local/Kelvaroq/data");
    assert_eq!(found(id, &kelvaroq, &game, &env), saves(&data));

    let id = LayerId::LarpMoreBetter;
    let (more_better, game) = layer(id, &root);
    let data = more_better.join("data");
    assert_eq!(found(id, &more_better, &game, &env), saves(&data));

    let id = LayerId::VictoryBogdy;
    let (bogdy, game) = layer(id, &root);
    let data = root.join("local/VIctoryBogdy/data");
    assert_eq!(found(id, &bogdy, &game, &env), saves(&data));
}

#[test]
fn pengvin_keeps_them_where_its_config_says() {
    let root = folder("pengvin");
    let (pengvin, game) = layer(LayerId::Pengvin, &root);
    let home = root.join("home");
    let env = environment(&root, &[("HOME", &home)]);
    let id = LayerId::Pengvin;
    let saves = |data: PathBuf| data.join("7952987A").join("saves");
    let own = home.join(".local/share").join("PengVIn/saves");
    assert_eq!(found(id, &pengvin, &game, &env), saves(own));

    let config = home.join(".config/PengVIn/config.toml");
    let named = [
        ("\"~/mine\"", home.join("mine")),
        ("\"beside\"", pengvin.join("beside")),
    ];
    for (value, data) in named {
        write(&config, &format!("[paths]\nsaves = {value}\n"));
        assert_eq!(found(id, &pengvin, &game, &env), saves(data));
    }
    for broken in [
        "paths = [",
        "[paths]\nsaves = 3\n",
        "[paths]\nsaves = \"\"\n",
    ] {
        write(&config, broken);
        let unknown = find(profile(id), &pengvin, &game, &env);
        assert!(matches!(unknown, Err(Error::ModFile { .. })), "{unknown:?}");
    }

    let (xdg, data) = (root.join("xdg"), root.join("share"));
    write(&xdg.join("PengVIn/config.toml"), "[title]\n");
    let moved = [("XDG_CONFIG_HOME", &*xdg), ("XDG_DATA_HOME", &*data)];
    let env = environment(&root, &moved);
    assert_eq!(
        found(id, &pengvin, &game, &env),
        saves(data.join("PengVIn/saves"))
    );
}

#[test]
fn nothing_is_guessed() {
    let root = folder("guess");
    let env = environment(&root, &[]);
    let (clancy, game) = layer(LayerId::Clancy, &root);
    for id in [LayerId::Larp, LayerId::LarpAmd, LayerId::Revictory] {
        assert_eq!(find(profile(id), &clancy, &game, &env).expect("fine"), None);
    }
    for broken in ["<Game/>", "<Game><TitleId>seven</TitleId></Game>"] {
        write(&root.join("game/MicrosoftGame.config"), broken);
        let none = find(profile(LayerId::Clancy), &clancy, &game, &env);
        assert!(matches!(none, Err(Error::NoTitleId(_))), "{none:?}");
    }
    fs::remove_file(root.join("game/MicrosoftGame.config")).expect("gone");
    let none = find(profile(LayerId::Clancy), &clancy, &game, &env);
    assert!(matches!(none, Err(Error::NoTitleId(_))), "{none:?}");
}
