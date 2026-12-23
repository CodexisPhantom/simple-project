//! What the callbacks do to the files, with a window that nobody sees.

use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use slint::Model;
use slint::platform::software_renderer::MinimalSoftwareWindow;

use super::*;
use crate::screens::tests::CLIPBOARD;
use crate::ui::{Candidate, Layer, Verdict};

/// A window as the program makes it: with nothing in it.
fn open() -> (App, Rc<MinimalSoftwareWindow>) {
    let (app, window) = crate::screens::tests::open();
    app.set_layer(Layer::default());
    app.set_candidates(list(Vec::new()));
    (app, window)
}

/// A folder of its own for each test, empty.
fn folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("sixm-wiring-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).expect("a folder");
    folder
}

/// Everything a user has, below one folder.
fn places(folder: &Path) -> Places {
    let mut environment = Environment::new(folder.join("AppData"), std::path::MAIN_SEPARATOR);
    let home = folder.to_string_lossy().into_owned();
    environment.variables.insert("USERPROFILE".to_owned(), home);
    Places {
        data: folder.to_owned(),
        exports: vec![folder.join("exports")],
        environment,
    }
}

/// A release of larp-amd, as it is unpacked.
fn layer(folder: &Path) -> PathBuf {
    let root = folder.join("Downloads").join("larp-amd-4.7.4");
    fs::create_dir_all(root.join("bin")).expect("folders");
    for name in ["bin/larp.exe", "launcher.cmd", "bindings.ini", "play.log"] {
        fs::write(root.join(name), name).expect("a file");
    }
    root
}

fn text(path: &Path) -> slint::SharedString {
    path.to_string_lossy().as_ref().into()
}

fn saved(folder: &Path) -> Settings {
    SettingsFile::load(folder.join("config.toml")).1
}

#[test]
fn what_the_user_sets_is_there_the_next_time() {
    let folder = folder("settings");
    let (app, _window) = open();
    let _shell = Shell::new(&app, places(&folder));
    assert_eq!(app.get_favorites().row_count(), 0, "nothing is known yet");

    app.invoke_star("play.example.net".into());
    assert_eq!(app.get_favorites().row_count(), 1);
    assert_eq!(app.get_recent().row_count(), 1);
    app.invoke_set_include_dumps(false);
    app.invoke_set_check_on_start(false);
    let game = folder.join("game.exe");
    app.invoke_set_game(text(&game));
    assert!(app.get_is_game_wrong(), "there is no such file");
    fs::write(&game, "").expect("a file");
    // The way Explorer copies a path.
    app.invoke_set_game(format!("\"{}\"", game.display()).into());
    assert!(!app.get_is_game_wrong());

    let settings = saved(&folder);
    assert_eq!(settings.favorites.servers, ["play.example.net:30210"]);
    assert!(!settings.report.include_dumps);
    assert!(!settings.updates.auto_check_on_start);
    assert_eq!(settings.game.exe, game);
}

#[test]
fn a_channel_changes_only_after_the_question() {
    let folder = folder("channel");
    let (app, _window) = open();
    let _shell = Shell::new(&app, places(&folder));
    app.invoke_set_channel(1);
    assert_eq!(app.get_channel(), 0);
    let ask = app.get_ask();
    assert_eq!(ask.question, Question::Channel);
    app.invoke_agreed(ask);
    assert_eq!(app.get_channel(), 1);
    assert_eq!(saved(&folder).channel, Channel::Beta);
}

#[test]
fn settings_that_cannot_be_saved_are_said_once_and_still_hold() {
    let folder = folder("read-only");
    fs::write(folder.join("config.toml"), "schema = 9").expect("a file");
    let (app, _window) = open();
    let shell: Rc<Shell> = Shell::new(&app, places(&folder));
    assert_eq!(app.get_trouble().problem, Problem::SettingsRefused);
    assert!(app.get_is_read_only());
    app.set_trouble(Trouble::default());
    app.invoke_set_include_dumps(false);
    assert_eq!(app.get_trouble().problem, Problem::None);
    assert!(!shell.state().settings.report.include_dumps);
    let content = fs::read_to_string(folder.join("config.toml")).expect("a file");
    assert_eq!(content, "schema = 9");
}

#[test]
fn the_first_start_finds_the_layer_and_the_second_knows_it() {
    let folder = folder("first");
    let root = layer(&folder);
    let (app, _window) = open();
    let shell = Shell::new(&app, places(&folder));
    shell.find_layer();
    assert_eq!(app.get_layer().state, LayerState::Searching);
    shell.finish_jobs();
    assert_eq!(
        app.get_layer().state,
        LayerState::None,
        "the user has the last word"
    );
    let found = app.get_candidates();
    assert_eq!(found.row_count(), 1);

    app.invoke_connect("play.example.net".into());
    assert_eq!(app.get_trouble().problem, Problem::NoLayer);
    app.invoke_choose_layer(found.row_data(0).expect("a row"));
    shell.finish_jobs();
    let chosen = app.get_layer();
    assert_eq!(chosen.state, LayerState::Ready);
    assert_eq!(chosen.root, text(&root));
    assert_eq!(app.get_versions().client.verdict, Verdict::Missing);
    let install = folder.join("AppData").join("larp").join("mods");
    assert_eq!(saved(&folder).install.mods_folder, install);

    app.invoke_connect("play.example.net".into());
    assert_eq!(app.get_trouble().problem, Problem::NoGame);
    assert_eq!(app.get_recent().row_count(), 0, "nobody went there");

    // The next start asks nothing.
    let shell = Shell::new(&app, places(&folder));
    shell.find_layer();
    shell.finish_jobs();
    assert_eq!(app.get_layer().state, LayerState::Ready);

    // An update of the layer has other files.
    fs::remove_file(root.join("bindings.ini")).expect("gone");
    shell.find_layer();
    shell.finish_jobs();
    assert_eq!(app.get_layer().state, LayerState::Changed);
    assert_eq!(app.get_candidates().row_count(), 1, "what is there now");
    fs::remove_dir_all(&root).expect("gone");
    shell.find_layer();
    shell.finish_jobs();
    assert_eq!(app.get_layer().state, LayerState::ChosenMissing);
}

#[test]
fn a_folder_with_two_layers_asks_once() {
    let folder = folder("two");
    let root = folder.join("Downloads").join("larp");
    fs::create_dir_all(root.join("bin")).expect("folders");
    for name in [
        "bin/larp.exe",
        "LICENSE.txt",
        "ReVictory-RDNA3.exe",
        ".revictory-bundle",
    ] {
        fs::write(root.join(name), name).expect("a file");
    }
    let (app, _window) = open();
    let shell = Shell::new(&app, places(&folder));
    // The folder above, in quotes, is what a user has at hand.
    let above = root.parent().expect("a folder");
    app.invoke_look_into(format!("\"{}\"", above.display()).into());
    shell.finish_jobs();
    assert!(app.get_is_ambiguous());
    let rows: Vec<Candidate> = app.get_candidates().iter().collect();
    assert_eq!(rows.len(), 2);
    let larp = rows.into_iter().find(|it| it.name == "larp");
    app.invoke_choose_layer(larp.expect("one of them"));
    shell.finish_jobs();
    assert!(!app.get_is_ambiguous());
    assert!(saved(&folder).layer.expect("a layer").chosen);

    let shell = Shell::new(&app, places(&folder));
    shell.find_layer();
    shell.finish_jobs();
    assert_eq!(app.get_layer().state, LayerState::Ready);

    app.invoke_look_into(text(&folder.join("nowhere")));
    shell.finish_jobs();
    assert_eq!(app.get_trouble().problem, Problem::UnknownFolder);
}

/// A shell with a layer, whose jobs are done.
fn with_layer(app: &App, folder: &Path) -> (Rc<Shell>, PathBuf) {
    let root = layer(folder);
    let shell = Shell::new(app, places(folder));
    app.invoke_look_into(text(&root));
    shell.finish_jobs();
    assert_eq!(app.get_layer().state, LayerState::Ready);
    (shell, root)
}

#[test]
fn a_file_that_is_not_of_sixm_stays_whatever_the_user_answers() {
    let folder = folder("copies");
    let (app, _window) = open();
    let (shell, root) = with_layer(&app, &folder);
    let foreign = root.join("mods").join("sixm-client.dll");
    fs::create_dir_all(foreign.parent().expect("a folder")).expect("a folder");
    fs::write(&foreign, "not a DLL").expect("a file");
    app.invoke_look_at_copies();
    shell.finish_jobs();
    assert_eq!(app.get_mods_folders().row_count(), 3);
    let copy = app.get_copies().row_data(0).expect("a copy");
    assert!(copy.wins && !copy.ours && !copy.installed);

    app.invoke_remove_copy(copy);
    let ask = app.get_ask();
    assert_eq!(
        (ask.question, &ask.subject),
        (Question::RemoveCopy, &text(&foreign))
    );
    app.invoke_agreed(ask);
    shell.finish_jobs();
    assert!(foreign.exists());
}

#[test]
fn a_report_is_shown_before_it_is_written() {
    let folder = folder("report");
    let (app, _window) = open();
    let (shell, _root) = with_layer(&app, &folder);
    let exports = folder.join("exports");
    app.invoke_prepare_report();
    shell.finish_jobs();
    let names: Vec<_> = app
        .get_report()
        .iter()
        .map(|it| it.name.to_string())
        .collect();
    assert_eq!(names, ["config.json", "layer/play.log"]);
    assert!(!app.get_has_dumps());
    assert!(
        !exports.exists(),
        "nothing is written before the user says so"
    );

    app.invoke_write_report();
    shell.finish_jobs();
    let written = PathBuf::from(app.get_report_written().as_str());
    assert!(
        written.starts_with(&exports) && written.is_file(),
        "{written:?}"
    );
    assert_eq!(app.get_report().row_count(), 0);
}

#[test]
fn a_bad_address_starts_nothing() {
    let folder = folder("address");
    let (app, _window) = open();
    let _shell = Shell::new(&app, places(&folder));
    app.invoke_connect("play example net".into());
    assert!(app.get_is_address_wrong());
    assert_eq!(app.get_trouble().problem, Problem::BadAddress);
    app.invoke_copy_trouble();
    let copied = CLIPBOARD.take();
    assert!(
        copied.starts_with("That is not a server address\n"),
        "{copied}"
    );
    assert_eq!(copied.lines().count(), 3, "what, why, and the details");
}
