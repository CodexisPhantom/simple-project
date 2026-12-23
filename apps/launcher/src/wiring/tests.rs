//! What the callbacks do to the files, with a window that nobody sees.

use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use slint::Model;

use super::*;
use crate::screens::tests::open;

/// A folder of its own for each test, empty.
fn folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("sixm-wiring-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).expect("a folder");
    folder
}

fn saved(folder: &std::path::Path) -> Settings {
    SettingsFile::load(folder.join("config.toml")).1
}

#[test]
fn what_the_user_sets_is_there_the_next_time() {
    let folder = folder("settings");
    let (app, _window) = open();
    let _shell = Shell::new(&app, folder.clone());
    assert_eq!(app.get_favorites().row_count(), 0, "nothing is known yet");

    app.invoke_star("play.example.net".into());
    assert_eq!(app.get_favorites().row_count(), 1);
    assert_eq!(app.get_recent().row_count(), 1);
    app.invoke_set_include_dumps(false);
    app.invoke_set_check_on_start(false);
    let game = folder.join("game.exe");
    app.invoke_set_game(game.to_string_lossy().as_ref().into());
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
    let _shell = Shell::new(&app, folder.clone());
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
    let shell: Rc<Shell> = Shell::new(&app, folder.clone());
    assert_eq!(app.get_trouble().problem, Problem::SettingsRefused);
    assert!(app.get_is_read_only());
    app.set_trouble(Trouble::default());
    app.invoke_set_include_dumps(false);
    assert_eq!(app.get_trouble().problem, Problem::None);
    assert!(!shell.state().settings.report.include_dumps);
    let content = fs::read_to_string(folder.join("config.toml")).expect("a file");
    assert_eq!(content, "schema = 9");
}
