//! What the callbacks do to the files, with a window that nobody sees.

use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Barrier, Mutex};

use sixm_layers::update::{Body, UpdateSource};
use slint::Model;
use slint::platform::software_renderer::MinimalSoftwareWindow;

use super::*;
use crate::screens::tests::CLIPBOARD;
#[cfg(unix)]
use crate::ui::Leg;
use crate::ui::{Candidate, Layer, LayerState, Notice, SpotKind, Verdict, Wanted};

#[path = "../../../../crates/adapters/layers/tests/common/mod.rs"]
mod common;
#[path = "../../../../crates/adapters/layers/tests/common/server.rs"]
mod server;

mod account;
mod browser;
mod http;
mod report;
#[cfg(unix)]
mod ticket;
#[cfg(unix)]
mod together;

use server::Server;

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
    /// Nothing runs, whatever the machine of the test does.
    struct Quiet;
    impl ProcessProbe for Quiet {
        fn running(&self, _: &str, _: &Path) -> std::io::Result<Option<u32>> {
            Ok(None)
        }
    }
    Places {
        program: std::env::current_exe().ok(),
        probe: Arc::new(Quiet),
        data: folder.to_owned(),
        exports: vec![folder.join("exports")],
        updates: None,
        store: None,
        ask: |_| None,
        open: |_| {},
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
    let shell = Shell::new(&app, places(&folder));
    assert_eq!(app.get_favorites().row_count(), 0, "nothing is known yet");

    app.invoke_star("play.example.net".into());
    assert_eq!(app.get_favorites().row_count(), 1);
    assert_eq!(app.get_recent().row_count(), 1);
    app.invoke_set_include_dumps(false);
    app.invoke_set_check_on_start(false);
    let game = find_game(&app, &shell, &folder);

    let settings = saved(&folder);
    assert_eq!(settings.favorites.servers, ["play.example.net:30210"]);
    assert!(!settings.report.include_dumps);
    assert!(!settings.updates.auto_check_on_start);
    assert_eq!(settings.game.exe, game);
}

#[test]
fn the_name_as_a_guest_is_kept_unless_it_is_too_long() {
    use crate::screens::tests::{BIG, click, press, shoot};

    let folder = folder("guest-name");
    let file = folder.join("config.toml");
    fs::write(&file, "# mine\n[client]\nname = 'Bo'   # since May\n").expect("a file");
    let (app, window) = open();
    let _shell = Shell::new(&app, places(&folder));
    assert_eq!(app.get_guest_name(), "Bo");
    app.set_screen(Screen::Settings);
    shoot(&window, "settings-name", BIG);
    // Typed into the field itself: behind what is in it.
    click(&window, 900.0, 322.0);
    press(&window, "b");
    assert_eq!(saved(&folder).client.name, "Bob");

    app.invoke_set_guest_name("Ann".into());
    assert_eq!(saved(&folder).client.name, "Ann");
    let content = fs::read_to_string(&file).expect("a file");
    assert!(content.contains("# mine\n[client]\n"), "{content}");
    assert!(content.contains("   # since May"), "{content}");

    // 33 of these are 66 bytes, and a name has 64 on its way to the other players.
    let long = "\u{e9}".repeat(33);
    app.set_guest_name(long.as_str().into());
    app.invoke_set_guest_name(long.as_str().into());
    assert!(app.get_is_name_wrong());
    assert_eq!(saved(&folder).client.name, "Ann");
    shoot(&window, "settings-name-wrong", BIG);

    app.invoke_set_guest_name("\u{e9}".repeat(32).into());
    assert!(!app.get_is_name_wrong());
    assert_eq!(saved(&folder).client.name, "\u{e9}".repeat(32));
    app.invoke_set_guest_name("".into());
    assert_eq!(saved(&folder).client.name, "");
}

#[test]
fn the_licenses_of_other_software_are_written_where_the_player_can_read_them() {
    let folder = folder("licenses");
    let (app, _window) = open();
    let _shell = Shell::new(&app, places(&folder));
    app.invoke_show_licenses();
    let file = folder.join("licenses.txt");
    assert_eq!(app.get_licenses_file(), text(&file));
    assert!(!app.get_licenses_failed());
    let written = fs::read_to_string(file).expect("written");
    for of in ["slint 1.19.1", "luau0-src", "the Overpass font"] {
        assert!(written.contains(of), "{of}");
    }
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
    assert_eq!(app.get_layer().state, LayerState::Updated);
    assert_eq!(app.get_versions().layer.verdict, Verdict::Differs);
    // Another layer in the same folder is a question for the user.
    fs::remove_file(root.join("launcher.cmd")).expect("gone");
    fs::write(root.join("LICENSE.txt"), "").expect("a file");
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
    app.invoke_browse(Wanted::Layer);
    app.invoke_browse_to(format!("\"{}\"", above.display()).into());
    shell.finish_jobs();
    app.invoke_use_folder();
    shell.finish_jobs();
    assert_eq!(app.get_browsing().wanted, Wanted::None);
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

    let empty = folder.join("Downloads").join("empty");
    fs::create_dir(&empty).expect("a folder");
    app.invoke_browse(Wanted::Layer);
    app.invoke_browse_to(text(&empty));
    shell.finish_jobs();
    app.invoke_use_folder();
    shell.finish_jobs();
    assert_eq!(app.get_trouble().problem, Problem::UnknownFolder);
    assert_eq!(app.get_browsing().wanted, Wanted::Layer, "the user goes on");
}

/// Puts a file that passes for the game into the folder, and goes there.
fn find_game(app: &App, shell: &Rc<Shell>, folder: &Path) -> PathBuf {
    let game = folder.join("Games").join(browse::GAME);
    fs::create_dir_all(folder.join("Games")).expect("a folder");
    fs::write(&game, "").expect("a file");
    let manifest = "<Game><TitleId>7952987A</TitleId></Game>";
    fs::write(folder.join("Games/MicrosoftGame.config"), manifest).expect("a file");
    app.invoke_browse(Wanted::Game);
    app.invoke_browse_to(text(&folder.join("Games")));
    shell.finish_jobs();
    app.invoke_use_folder();
    assert_eq!(app.get_notice(), Notice::GameSaved);
    game
}

fn names(app: &App) -> Vec<String> {
    let folders = app.get_browsing().folders;
    folders.iter().map(Into::into).collect()
}

#[test]
fn a_user_goes_from_folder_to_folder() {
    let folder = folder("browse");
    let root = layer(&folder);
    let games = folder.join("Games");
    for name in ["beta", ".hidden", "Alpha"] {
        fs::create_dir_all(games.join(name)).expect("folders");
    }
    fs::write(games.join("a file"), "").expect("a file");
    let (app, _window) = open();
    let shell = Shell::new(&app, places(&folder));

    app.invoke_browse(Wanted::Layer);
    shell.finish_jobs();
    let begin = app.get_browsing();
    assert_eq!(begin.folder, text(&folder.join("Downloads")));
    assert_eq!((names(&app).len(), begin.found.as_str()), (1, ""));
    let spots: Vec<_> = app.get_spots().iter().map(|it| it.kind).collect();
    assert_eq!(spots[..2], [SpotKind::Downloads, SpotKind::Home]);
    app.invoke_browse_to(begin.folders.row_data(0).expect("the layer"));
    shell.finish_jobs();
    assert_eq!(app.get_browsing().folder, text(&root));
    assert_eq!(app.get_browsing().found, "larp-amd");

    // Up again, with the folder in hand that the user comes from.
    app.invoke_browse_up();
    shell.finish_jobs();
    app.invoke_browse_up();
    shell.finish_jobs();
    assert_eq!(app.get_browsing().folder, text(&folder));
    let at = usize::try_from(app.get_browsing().at).expect("a row");
    assert_eq!(names(&app)[at], "Downloads");

    // The path of a file leads to its folder, and one that is nowhere says so.
    app.invoke_browse_to(text(&games.join("a file")));
    shell.finish_jobs();
    assert_eq!(app.get_browsing().folder, text(&games));
    assert_eq!(names(&app), ["Alpha", "beta", ".hidden"]);
    app.invoke_browse_to("nowhere".into());
    shell.finish_jobs();
    assert!(app.get_browsing().is_refused);

    // A folder that comes too late does not bring the browser back.
    app.invoke_browse_up();
    app.invoke_stop_browsing();
    shell.finish_jobs();
    assert_eq!(app.get_browsing().wanted, Wanted::None);
}

#[test]
fn a_folder_without_the_game_is_not_taken() {
    let folder = folder("no-game");
    let (app, _window) = open();
    let shell = Shell::new(&app, places(&folder));
    app.invoke_browse(Wanted::Game);
    app.invoke_browse_to(text(&folder));
    shell.finish_jobs();
    assert_eq!(app.get_browsing().found, "");
    app.invoke_use_folder();
    shell.finish_jobs();
    assert_eq!(app.get_browsing().wanted, Wanted::Game);
    assert!(!app.get_has_game());
}

/// A shell with a layer, whose jobs are done.
fn with_layer(app: &App, folder: &Path) -> (Rc<Shell>, PathBuf) {
    let root = layer(folder);
    let shell = Shell::new(app, places(folder));
    shell.look_into(root.clone());
    shell.finish_jobs();
    assert_eq!(app.get_layer().state, LayerState::Ready);
    assert!(app.get_layer().keeps_no_copies, "nobody has read larp-amd");
    (shell, root)
}

/// The client where it belongs, and a file that passes for the game.
fn with_client(app: &App, folder: &Path) -> (Rc<Shell>, PathBuf) {
    let (shell, root) = with_layer(app, folder);
    let (_, _, folders) = shell.in_use().expect("a layer");
    fs::create_dir_all(&folders.install).expect("folders");
    let client = folders.install.join("sixm-client.dll");
    fs::write(&client, common::dll("SixM", "0.1.0")).expect("a file");
    find_game(app, &shell, folder);
    (shell, root)
}

#[test]
fn a_copy_of_sixm_goes_after_the_question() {
    let folder = folder("remove");
    let (app, _window) = open();
    let (shell, root) = with_client(&app, &folder);
    let old = root.join("mods").join("SixM-Client.dll");
    fs::create_dir_all(root.join("mods")).expect("a folder");
    fs::write(&old, common::dll("SixM", "0.0.9")).expect("a file");
    app.invoke_look_at_copies();
    shell.finish_jobs();
    let copies: Vec<_> = app.get_copies().iter().collect();
    assert_eq!(copies.len(), 2);
    assert!(copies[0].wins && copies[0].ours && !copies[0].installed);
    assert_eq!(app.get_versions().client.value, "0.1.0");

    // It would run in the place of the installed one.
    app.invoke_connect("play.example.net".into());
    shell.finish_jobs();
    let trouble = app.get_trouble();
    assert_eq!(
        (trouble.problem, trouble.details),
        (Problem::Shadowed, text(&old))
    );

    app.invoke_remove_copy(copies[0].clone());
    assert!(old.exists(), "only asked so far");
    app.invoke_agreed(app.get_ask());
    assert_eq!(app.get_waits().removing, text(&old));
    shell.finish_jobs();
    assert_eq!(app.get_waits(), Waits::default());
    assert_eq!(app.get_notice(), Notice::CopyRemoved);
    assert!(!old.exists());
    assert_eq!(app.get_copies().row_count(), 1);

    app.invoke_take_away();
    app.invoke_agreed(app.get_ask());
    assert!(app.get_waits().taking_away);
    shell.finish_jobs();
    assert_eq!(app.get_waits(), Waits::default());
    assert_eq!(app.get_notice(), Notice::TakenAway);
    assert_eq!(app.get_copies().row_count(), 0);
    app.invoke_connect("play.example.net".into());
    shell.finish_jobs();
    assert_eq!(app.get_trouble().problem, Problem::NoClient);
    assert_eq!(app.get_screen(), Screen::Home);
}

/// A build of a developer: no update server, and the client as cargo leaves it.
#[test]
fn without_an_update_server_the_client_beside_the_launcher_is_installed() {
    let folder = folder("beside");
    let (app, _window) = open();
    let (_, root) = with_layer(&app, &folder);
    let built = folder.join("release").join("sixm_client.dll");
    fs::create_dir_all(built.parent().expect("a folder")).expect("folders");
    let mut places = places(&folder);
    places.program = Some(built.with_file_name("sixm-launcher.exe"));
    let shell = Shell::new(&app, places);
    shell.look_into(root);
    shell.finish_jobs();
    find_game(&app, &shell, &folder);
    // The layer has never made its mods folder.
    let target = client(&shell);
    assert!(!target.parent().expect("a folder").exists());

    // Also over the one of the build before.
    for version in ["0.1.0", "0.2.0"] {
        fs::write(&built, common::dll("SixM", version)).expect("a file");
        app.invoke_connect("play.example.net".into());
        shell.finish_jobs();
        assert_eq!(app.get_trouble().problem, STARTED);
        assert_eq!(fs::read(&target).ok(), fs::read(&built).ok());
        assert_eq!(app.get_versions().client.value, version);
    }
}

/// As on Linux, where no prefix of a layer is known: the layer is found, nothing goes into it, and the
/// user hears why.
#[test]
fn without_a_prefix_a_layer_is_shown_and_left_alone() {
    let folder = folder("prefix");
    let root = layer(&folder);
    let (app, _window) = open();
    let mut places = places(&folder);
    places.environment.local_appdata = PathBuf::new();
    let shell = Shell::new(&app, places);
    shell.look_into(root.clone());
    shell.finish_jobs();
    assert_eq!(app.get_layer().root, text(&root));

    app.invoke_connect("play.example.net".into());
    let trouble = app.get_trouble();
    assert_eq!(trouble.problem, Problem::NotLinuxRelease);
    assert_eq!(trouble.details, text(&root));
    assert!(!app.get_is_travelling());

    fs::create_dir(root.join("linux")).expect("a folder");
    fs::write(root.join("README-LINUX.txt"), "").expect("a file");
    app.set_trouble(Trouble::default());
    app.invoke_connect("play.example.net".into());
    assert_eq!(app.get_trouble().problem, Problem::NoProton);
    // Neither does an update put a client into it.
    app.set_trouble(Trouble::default());
    app.invoke_update();
    assert_eq!(app.get_trouble().problem, Problem::NoProton);
}

/// Without a layer there are still the links and the sign-in to take away.
#[test]
fn removing_sixm_needs_no_layer() {
    let folder = folder("no-layer-away");
    let (app, _window) = open();
    let shell = Shell::new(&app, places(&folder));
    app.invoke_take_away();
    app.invoke_agreed(app.get_ask());
    shell.finish_jobs();
    assert_eq!(app.get_waits(), Waits::default());
    assert_eq!(app.get_notice(), Notice::TakenAway);
}

/// The window of a user whose launcher knows an update server.
fn with_server(app: &App, folder: &Path, server: Server) -> (Rc<Shell>, Arc<Server>) {
    with_server_as(app, folder, server, places(folder).program)
}

/// The same for a launcher that was started from `program`.
fn with_server_as(
    app: &App,
    folder: &Path,
    server: Server,
    program: Option<PathBuf>,
) -> (Rc<Shell>, Arc<Server>) {
    let places = Places {
        program,
        ..places(folder)
    };
    let (shell, server) = served(app, places, server);
    shell.look_into(layer(folder));
    shell.finish_jobs();
    find_game(app, &shell, folder);
    (shell, server)
}

/// The window of a launcher at these places that asks this server.
fn served(app: &App, places: Places, server: Server) -> (Rc<Shell>, Arc<Server>) {
    struct Shared(Arc<Server>);
    impl UpdateSource for Shared {
        fn open(&self, channel: Channel, name: &str) -> std::io::Result<Body> {
            self.0.open(channel, name)
        }
    }
    let server = Arc::new(server);
    let updates = Updates {
        source: Box::new(Shared(Arc::clone(&server))),
        anchors: vec![server::anchor()],
        // PengVIn's client is for this one, whatever runs the test.
        processor: "x86_64",
        turn: Mutex::default(),
        begin: |swap| {
            let folder = swap.staged.parent().expect("a folder");
            fs::write(folder.join("began"), format!("{swap:?}"))
        },
    };
    let places = Places {
        updates: Some(Arc::new(updates)),
        ..places
    };
    (Shell::new(app, places), server)
}

fn client(shell: &Shell) -> PathBuf {
    let (_, _, folders) = shell.in_use().expect("a layer");
    folders.install.join("sixm-client.dll")
}

/// The layer of these tests is no program, so this is as far as a start gets.
const STARTED: Problem = Problem::NotStarted;

#[test]
fn a_revoked_release_key_leaves_the_client_as_it_is() {
    let folder = folder("revoked");
    fs::create_dir_all(folder.join("AppData").join("larp")).expect("folders");
    let (app, _window) = open();
    let old = common::dll("SixM", "0.1.0");
    let (shell, server) = with_server(&app, &folder, Server::offering(1, ("0.1.0", &old), None));
    app.invoke_update();
    shell.finish_jobs();
    assert_eq!(app.get_notice(), Notice::Updated);

    let new = common::dll("SixM", "0.2.0");
    server.offer(2, ("0.2.0", &new), None);
    server.revoke(&server::root());
    app.invoke_look_for_updates();
    shell.finish_jobs();
    let details = app.get_trouble().details;
    assert!(details.contains("was revoked"), "{details}");
    // Whoever has the key leaves the list out.
    server.remove("revoked.sig");
    app.invoke_update();
    shell.finish_jobs();
    assert_eq!(fs::read(client(&shell)).expect("installed"), old);
    let settings = saved(&folder);
    assert_eq!(settings.install.client_version, "0.1.0");
    assert_eq!(settings.updates.last_sequence_stable, 1);
}

#[test]
fn the_launcher_installs_and_renews_the_client() {
    let folder = folder("update");
    fs::create_dir_all(folder.join("AppData").join("larp")).expect("folders");
    let (app, _window) = open();
    let old = common::dll("SixM", "0.1.0");
    let (shell, server) = with_server(&app, &folder, Server::offering(1, ("0.1.0", &old), None));
    assert!(app.get_can_update());
    assert_eq!(app.get_versions().client.verdict, Verdict::Missing);

    app.invoke_look_for_updates();
    assert!(app.get_waits().updates);
    shell.finish_jobs();
    assert_eq!(app.get_waits(), Waits::default());
    assert_eq!(app.get_notice(), Notice::UpdateThere);
    assert!(!client(&shell).exists(), "only asked so far");

    app.invoke_update();
    assert_eq!(app.get_versions().client.verdict, Verdict::Arriving);
    shell.finish_jobs();
    assert_eq!(app.get_trouble().details, "");
    assert_eq!(app.get_notice(), Notice::Updated);
    assert_eq!(fs::read(client(&shell)).expect("installed"), old);
    assert_eq!(app.get_versions().client.verdict, Verdict::Current);
    let settings = saved(&folder);
    assert_eq!(settings.install.client_version, "0.1.0");
    assert_eq!(settings.updates.last_sequence_stable, 1);
    assert!(settings.updates.last(Channel::Stable).is_some());
    assert!(settings.updates.last(Channel::Beta).is_none());
    assert!(settings.updates.last_check.ends_with('Z'));
    let left = fs::read_dir(folder.join("updates")).expect("a folder");
    assert_eq!(left.count(), 0);
    app.invoke_look_for_updates();
    shell.finish_jobs();
    assert_eq!(app.get_notice(), Notice::UpToDate);

    // The next one comes on the way to a server.
    let new = common::dll("SixM", "0.2.0");
    server.offer(2, ("0.2.0", &new), None);
    app.invoke_look_for_updates();
    shell.finish_jobs();
    assert_eq!(app.get_versions().client.other, "0.2.0");
    app.invoke_connect("play.example.net".into());
    shell.finish_jobs();
    assert_eq!(app.get_trouble().problem, STARTED);
    assert_eq!(fs::read(client(&shell)).expect("installed"), new);

    // One that does not come keeps nobody from playing with what is there.
    server.offer(3, ("0.3.0", &old), None);
    app.invoke_look_for_updates();
    shell.finish_jobs();
    server.fail(2);
    app.invoke_connect("play.example.net".into());
    shell.finish_jobs();
    assert_eq!(app.get_trouble().problem, STARTED);
    assert_eq!(server.failures.load(Ordering::Relaxed), 0, "it was asked");
    assert_eq!(fs::read(client(&shell)).expect("still there"), new);

    // Older than one that was there before.
    server.offer(1, ("0.1.0", &old), None);
    app.invoke_look_for_updates();
    shell.finish_jobs();
    assert_eq!(app.get_trouble().problem, Problem::UpdateRefused);
    assert_eq!(saved(&folder).updates.last_sequence_stable, 3);
}

/// As on Linux before a layer is set up: the launcher is renewed all the same.
#[test]
fn a_launcher_without_a_layer_is_renewed_too() {
    let folder = folder("no-layer");
    fs::create_dir_all(folder.join("AppData").join("larp")).expect("folders");
    let (app, _window) = open();
    let new = b"the new launcher";
    let server = Server::default();
    *server.launcher.lock().expect("no panic") = Some(format!(
        "min_version = \"9.0.0\"\n[[launcher.platform]]\ntarget = \"{}\"\nfile = \"launcher\"\n\
         sha256 = \"{}\"\nsize = {}\n",
        update::TARGET,
        sixm_layers::FileDigest::of(new),
        new.len()
    ));
    server.offer(1, ("9.0.0", &common::dll("SixM", "9.0.0")), None);
    server.put("launcher", new);
    // Where it was started from, which is not asked again: another file may be there by now.
    let started_from = folder.join("bin").join("sixm-launcher");
    let (shell, _server) = with_server_as(&app, &folder, server, Some(started_from.clone()));
    shell.change(|it| it.layer = None);

    app.invoke_look_for_updates();
    shell.finish_jobs();
    app.invoke_update();
    assert_eq!(app.get_ask().question, Question::Launcher);
    app.invoke_agreed(app.get_ask());
    shell.finish_jobs();
    assert_eq!(app.get_trouble().problem, Problem::None);
    let began = fs::read_to_string(folder.join("updates").join("began")).expect("the swap");
    let target = format!("target: {started_from:?}");
    assert!(began.contains(&target), "{began}");
}

#[test]
fn a_launcher_that_is_too_old_makes_way_for_the_new_one() {
    let folder = folder("launcher");
    fs::create_dir_all(folder.join("AppData").join("larp")).expect("folders");
    let (app, _window) = open();
    let new = b"the new launcher";
    let dll = common::dll("SixM", "9.0.0");
    let server = Server::default();
    let offer = |server: &Server, sequence, target: &str| {
        let digest = sixm_layers::FileDigest::of(new);
        let lines = format!(
            "min_version = \"9.0.0\"\n[[launcher.platform]]\ntarget = \"{target}\"\n\
             file = \"launcher.exe\"\nsha256 = \"{digest}\"\nsize = {}\n",
            new.len()
        );
        *server.launcher.lock().expect("no panic") = Some(lines);
        server.offer(sequence, ("9.0.0", &dll), None);
    };
    offer(&server, 1, update::TARGET);
    server.put("launcher.exe", new);
    let (shell, server) = with_server(&app, &folder, server);

    app.invoke_connect("play.example.net".into());
    shell.finish_jobs();
    assert_eq!(app.get_trouble().problem, Problem::None);
    let ask = app.get_ask();
    assert_eq!(ask.question, Question::Launcher);
    assert_eq!(ask.subject, "play.example.net:30210");
    assert!(!client(&shell).exists(), "this launcher could not start it");
    let launcher = app.get_versions().launcher;
    assert_eq!(
        (launcher.verdict, &*launcher.other),
        (Verdict::NewerAvailable, "9.0.0")
    );

    app.invoke_agreed(ask);
    assert_eq!(app.get_versions().launcher.verdict, Verdict::Arriving);
    shell.finish_jobs();
    assert_eq!(app.get_trouble().problem, Problem::None);
    let updates = folder.join("updates");
    assert_eq!(
        fs::read(updates.join("launcher.exe.part")).expect("staged"),
        new
    );
    let began = fs::read_to_string(updates.join("began")).expect("the helper");
    assert!(began.contains("sixm://play.example.net:30210"), "{began}");

    // There is none for this system.
    fs::remove_file(updates.join("began")).expect("removed");
    offer(&server, 2, "another-system");
    app.set_ask(Ask::default());
    app.invoke_update();
    assert_eq!(app.get_ask().question, Question::Launcher);
    app.invoke_agreed(app.get_ask());
    shell.finish_jobs();
    assert_eq!(app.get_trouble().problem, Problem::LauncherTooOld);
    assert!(!updates.join("began").exists());

    // What the helper left is said at the next start, once.
    app.set_trouble(Trouble::default());
    fs::write(updates.join("last-error.txt"), "it still runs").expect("a file");
    shell.start_updates();
    assert_eq!(app.get_trouble().problem, Problem::LauncherStays);
    assert_eq!(app.get_trouble().details, "it still runs");
    app.set_trouble(Trouble::default());
    shell.start_updates();
    assert_eq!(app.get_trouble().problem, Problem::None);
}

#[test]
fn without_a_connection_the_client_can_come_later() {
    let folder = folder("offline");
    fs::create_dir_all(folder.join("AppData").join("larp")).expect("folders");
    let (app, _window) = open();
    let dll = common::dll("SixM", "0.1.0");
    let (shell, server) = with_server(&app, &folder, Server::offering(1, ("0.1.0", &dll), None));
    server.fail(2);
    app.invoke_connect("play.example.net".into());
    assert_eq!(app.get_screen(), Screen::Progress);
    shell.finish_jobs();
    assert_eq!(app.get_trouble().problem, Problem::Offline);
    assert_eq!(app.get_screen(), Screen::Home);
    assert!(app.get_can_retry());
    app.invoke_retry();
    shell.finish_jobs();
    assert_eq!(app.get_trouble().problem, STARTED);
    assert!(client(&shell).exists());
}

#[test]
fn a_user_who_turns_back_stops_the_download() {
    let folder = folder("turn-back");
    fs::create_dir_all(folder.join("AppData").join("larp")).expect("folders");
    let (app, _window) = open();
    // More than one piece.
    let dll = vec![7; 4 << 20];
    let (shell, server) = with_server(&app, &folder, Server::offering(1, ("0.1.0", &dll), None));
    let halt = Arc::new(Barrier::new(2));
    *server.halt.lock().expect("no panic") = Some(Arc::clone(&halt));
    app.invoke_connect("play.example.net".into());
    while server.requests() == 0 {
        shell.look_at_jobs();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    app.invoke_cancel_trip();
    // The first piece is there and the launcher is told of it: it hears, and stops listening.
    halt.wait();
    shell.look_at_jobs();
    halt.wait();
    shell.finish_jobs();
    assert_eq!(app.get_trouble().problem, Problem::None);
    assert!(!client(&shell).exists());
    assert!(!app.get_is_travelling());
}

/// For where there is no bundle to ask about.
#[cfg(unix)]
fn no_question(_: &ConnectTarget) -> Option<ServerInfo> {
    panic!("a server is asked about its pages")
}

/// `none.example` says that it has no pages, `pages.example` that it has some. The others say
/// nothing, as an old server does.
fn says_pages(target: &ConnectTarget) -> Option<ServerInfo> {
    let pages = match &*target.host() {
        "none.example" => false,
        "pages.example" => true,
        _ => return None,
    };
    let said = serde_json::json!({
        "name": "Nights", "description": "", "region": "eu", "tags": [], "players_online": 0,
        "max_players": 1, "accounts": "off", "version": "0.1.0", "protocol": 1,
        "game_build": null, "server_key": "AAAA", "pages": pages,
    });
    serde_json::from_value(said).ok()
}

/// A launcher with its client and the game, whose channel has a browser bundle.
fn with_bundle(app: &App, folder: &Path) -> (Rc<Shell>, Arc<Server>) {
    let dll = common::dll("SixM", "0.1.0");
    let bundle = server::archive(&[("libcef.dll", b"the browser")]);
    let server = Server::offering(1, ("0.1.0", &dll), Some(("133.0.0", &bundle)));
    let places = Places {
        ask: says_pages,
        ..places(folder)
    };
    let (shell, server) = served(app, places, server);
    shell.look_into(layer(folder));
    shell.finish_jobs();
    find_game(app, &shell, folder);
    let file = client(&shell);
    fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
    fs::write(&file, &dll).expect("a file");
    shell.look_at_copies();
    shell.finish_jobs();
    (shell, server)
}

fn join(app: &App, shell: &Rc<Shell>, address: &str) -> Problem {
    app.set_trouble(Trouble::default());
    app.invoke_connect(address.into());
    shell.finish_jobs();
    app.get_trouble().problem
}

#[test]
fn the_browser_comes_before_the_first_join_unless_there_are_no_pages() {
    let folder = folder("pages-first");
    let (app, _window) = open();
    let (shell, server) = with_bundle(&app, &folder);
    let receipt = folder.join("cef/133.0.0/version.txt");
    assert_eq!(join(&app, &shell, "none.example"), STARTED);
    assert!(!folder.join("cef").exists());

    assert_eq!(join(&app, &shell, "play.example.net"), STARTED);
    assert!(receipt.is_file());
    assert_eq!(app.get_cef_version(), "133.0.0");
    assert!(saved(&folder).cef.installed);

    // Turning back once it is there has nothing to do with pages.
    app.set_trouble(Trouble::default());
    app.set_is_travelling(true);
    app.invoke_cancel_trip();
    assert_eq!(app.get_trouble().problem, Problem::None);

    // It is whole: not fetched again.
    let requests = server.requests();
    assert_eq!(join(&app, &shell, "pages.example"), STARTED);
    assert_eq!(server.requests(), requests);
}

#[test]
fn a_bundle_that_does_not_come_keeps_nobody_out() {
    let folder = folder("pages-lost");
    let (app, _window) = open();
    let (shell, server) = with_bundle(&app, &folder);
    server.remove("cef-133.0.0.bin");
    assert_eq!(join(&app, &shell, "pages.example"), Problem::NoPages);
    app.invoke_retry();
    shell.finish_jobs();
    assert_eq!(app.get_trouble().problem, STARTED, "without pages");
    // The next join tries again.
    assert_eq!(join(&app, &shell, "pages.example"), Problem::NoPages);

    // A channel without a bundle stops no join.
    server.offer(2, ("0.1.0", &common::dll("SixM", "0.1.0")), None);
    assert_eq!(join(&app, &shell, "pages.example"), STARTED);
    assert!(!folder.join("cef").exists());
}

#[test]
fn turning_back_from_the_browser_download_offers_to_start_without_it() {
    let folder = folder("pages-declined");
    let (app, _window) = open();
    let (shell, server) = with_bundle(&app, &folder);
    // More than one piece: it stops on the way, before anything is unpacked.
    let dll = common::dll("SixM", "0.1.0");
    server.offer(2, ("0.1.0", &dll), Some(("133.0.0", &vec![7; 4 << 20])));
    let halt = Arc::new(Barrier::new(2));
    *server.halt.lock().expect("no panic") = Some(Arc::clone(&halt));
    app.invoke_connect("play.example.net".into());
    let started = std::time::Instant::now();
    while app.get_trip().file != "SixM pages 133.0.0" {
        assert!(started.elapsed().as_secs() < 20, "never seen: the download");
        shell.look_at_jobs();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(app.get_trip().can_cancel);
    app.invoke_cancel_trip();
    assert!(!app.get_is_travelling());
    assert_eq!(app.get_trouble().problem, Problem::NoPages);
    halt.wait();
    halt.wait();
    shell.finish_jobs();
    app.invoke_retry();
    shell.finish_jobs();
    assert_eq!(app.get_trouble().problem, STARTED, "without pages");
    assert!(!folder.join("cef").exists());
}

#[test]
fn a_broken_bundle_is_repaired_or_left_out() {
    let folder = folder("pages");
    let (app, _window) = open();
    let (shell, server) = with_bundle(&app, &folder);
    let status = folder.join("cef-status.toml");
    fs::write(&status, "state = \"missing\"\nexpected = \"133.0.0\"\n").expect("a file");
    // A server without pages needs no repair.
    assert_eq!(join(&app, &shell, "none.example"), STARTED);
    assert!(status.exists());

    server.fail(2);
    assert_eq!(join(&app, &shell, "play.example.net"), Problem::NoPages);
    app.invoke_retry();
    shell.finish_jobs();
    assert_eq!(app.get_trouble().problem, STARTED, "without pages");

    assert_eq!(join(&app, &shell, "play.example.net"), STARTED);
    assert!(folder.join("cef/133.0.0/version.txt").is_file());
    assert!(!status.exists());
    assert_eq!(app.get_cef_version(), "133.0.0");
    assert!(saved(&folder).cef.installed);
}

/// Tests that start a program take turns: Linux does not run a file while another process has it open
/// for writing, and a process that starts has the files of all threads open for a moment.
#[cfg(unix)]
static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The program of the layer as a script that does what the test needs.
#[cfg(unix)]
fn plays(root: &Path, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    let program = root.join("bin").join("larp.exe");
    fs::write(&program, format!("#!/bin/sh\n{script}\n")).expect("a file");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("may run");
}

/// Writes what the client would, and lets the launcher look until `is_seen`.
#[cfg(unix)]
fn wait(shell: &Rc<Shell>, what: &str, is_seen: impl Fn(&App) -> bool) {
    let started = std::time::Instant::now();
    shell.finish_jobs();
    while !is_seen(&shell.app()) {
        assert!(started.elapsed().as_secs() < 20, "never seen: {what}");
        std::thread::sleep(std::time::Duration::from_millis(10));
        shell.look_at_journey();
    }
}

#[cfg(unix)]
#[test]
fn a_trip_from_the_button_to_the_server_and_back() {
    let _turn = TURN.lock();
    let folder = folder("trip");
    let (app, _window) = open();
    let (shell, root) = with_client(&app, &folder);
    // It ends as soon as the test takes the file away, and says how it was called.
    plays(
        &root,
        "echo \"$@\" > called; pwd >> called; while [ -e called ]; do sleep 0.02; done",
    );
    let file = folder.join("status").join("sixm-client.json");
    fs::create_dir_all(folder.join("status")).expect("a folder");
    fs::write(&file, "of an earlier start").expect("a file");

    app.invoke_connect("play.example.net:7".into());
    assert_eq!(app.get_screen(), Screen::Progress);
    assert_eq!(app.get_trip().leg, Leg::Files);
    wait(&shell, "the start", |app| app.get_trip().leg == Leg::Client);
    assert!(!file.exists());
    assert_eq!(app.get_last().address, "play.example.net:7");
    let called = root.join("called");
    wait(&shell, "the call", |_| {
        fs::read_to_string(&called).is_ok_and(|it| it.lines().count() == 2)
    });
    let call = fs::read_to_string(&called).expect("a file");
    let game = folder.join("Games").join(browse::GAME);
    assert!(
        call.starts_with(&format!("run {} --execute\n", game.display())),
        "{call}"
    );
    assert!(
        call.trim_end().ends_with("larp-amd-4.7.4"),
        "in the folder of the layer: {call}"
    );

    let report = |phase: &str, server: &str| {
        let client = shell
            .in_use()
            .expect("a layer")
            .2
            .install
            .join("sixm-client.dll");
        let pid = shell.state().journey.as_ref().expect("a journey").pid();
        let status = serde_json::json!({
            "schema": 1, "phase": phase, "loader_state": "initialised", "pid": pid,
            "written_unix_ms": 1, "dll_path": client, "dll_version": "0.1.0",
            "host_profile": "larp-amd", "protocol_version": 1, "server_state": server,
        });
        fs::write(&file, status.to_string()).expect("a file");
    };
    report("image_found", "none");
    wait(&shell, "the image", |app| app.get_trip().leg == Leg::Game);
    assert!(
        !app.get_trip().can_cancel,
        "the game is not ours to close by accident"
    );
    report("in_game", "connecting");
    wait(&shell, "the server", |app| {
        app.get_trip().leg == Leg::Server
    });
    report("in_game", "connected");
    wait(&shell, "the arrival", |app| {
        app.get_trip().leg == Leg::Arrived
    });
    assert_eq!(app.get_versions().protocol.value, "1");

    // Somewhere else, while the game runs: asked first, and never two games.
    app.invoke_connect("192.0.2.10".into());
    assert_eq!(app.get_ask().question, Question::Restart);
    assert_eq!(app.get_trip().leg, Leg::Arrived);
    app.set_ask(Ask::default());

    fs::remove_file(&called).expect("a file");
    wait(&shell, "the end", |app| !app.get_is_travelling());
    assert_eq!(app.get_trouble().problem, Problem::None, "a game may end");
    assert_eq!(app.get_screen(), Screen::Home);
}

/// As on Linux: the layer starts through its script, and what the client reads and writes is in the
/// Proton prefix that the script names. The script and `umu-run` are stand-ins.
#[cfg(unix)]
#[test]
fn a_trip_under_proton_goes_through_the_script_and_the_prefix() {
    let _turn = TURN.lock();
    let folder = folder("proton");
    let root = folder.join("clancy");
    for name in [
        "bin/clancy.exe",
        "linux/run.sh",
        "../tools/umu-run",
        "../proton/proton",
    ] {
        let file = root.join(name);
        fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
        fs::write(file, "").expect("a file");
    }
    let prefix = folder.join("prefix");
    let script = r#"prefix="$PWD/../prefix"
if [ "$1" = --print-env ]; then
  [ -d "$prefix" ] || { echo 'error: run linux/setup.sh first' >&2; exit 1; }
  echo "PROTONPATH:   $PWD/../proton"; echo "WINEPREFIX:   $prefix"; echo "CLANCY_DATA_DIR:   Z:$PWD/../data"; exit 0
fi
echo "$@ ${SIXM_LAUNCH-}" > called; while [ -e called ]; do sleep 0.02; done"#;
    fs::write(root.join("linux/run.sh"), script).expect("a script");

    let (app, _window) = open();
    let mut places = places(&folder);
    places.environment.local_appdata = PathBuf::new();
    let tools = format!("{}:/usr/bin:/bin", folder.join("tools").display());
    places
        .environment
        .variables
        .insert("PATH".to_owned(), tools);
    places.ask = no_question;
    let dll = common::dll("SixM", "0.1.0");
    let offered = Server::offering(1, ("0.1.0", &dll), Some(("133.0.0", b"a bundle")));
    let (shell, _server) = served(&app, places, offered);
    shell.look_into(root.clone());
    shell.finish_jobs();
    let install = shell.in_use().expect("a layer").2.install;
    assert_eq!(install, root.join("mods"), "no prefix is needed for this");
    fs::create_dir_all(&install).expect("folders");
    let client = install.join("sixm-client.dll");
    fs::write(&client, common::dll("SixM", "0.1.0")).expect("a file");
    let game = find_game(&app, &shell, &folder);
    let save = folder.join("data/7952987A/saves/slot");
    fs::create_dir_all(save.parent().expect("a folder")).expect("folders");
    fs::write(&save, "a save").expect("a file");

    app.invoke_connect("play.example.net:7".into());
    shell.finish_jobs();
    let trouble = app.get_trouble();
    assert_eq!(trouble.problem, Problem::LayerNotSetUp);
    assert!(
        trouble.details.contains("run linux/setup.sh"),
        "{}",
        trouble.details
    );

    fs::create_dir_all(prefix.join("pfx/drive_c/users/steamuser")).expect("folders");
    app.set_trouble(Trouble::default());
    app.invoke_connect("play.example.net:7".into());
    wait(&shell, "the start", |app| app.get_trip().leg == Leg::Client);
    let called = root.join("called");
    wait(&shell, "the call", |_| {
        fs::read_to_string(&called).is_ok_and(|it| it.ends_with('\n'))
    });
    let call = fs::read_to_string(&called).expect("a file");
    assert_eq!(
        call,
        format!("--no-tail {} \n", game.display()),
        "and no launch file"
    );

    app.invoke_visited(Screen::Settings);
    assert_eq!(app.get_saves().copies.row_count(), 1, "copied before");

    let data = shell.client_data();
    assert!(
        data.ends_with("pfx/drive_c/users/steamuser/AppData/Local/SixM"),
        "{data:?}"
    );
    assert!(data.join("launch/pending.json").is_file());
    assert!(data.join("config.toml").is_file());
    let request = fs::read_to_string(data.join("launch/pending.json")).expect("a file");
    let request: serde_json::Value = serde_json::from_str(&request).expect("JSON");
    // The client names the file as Wine does, and is another process than the script.
    let status = serde_json::json!({
        "schema": 1, "phase": "in_game", "loader_state": "initialised", "pid": 40,
        "launch_nonce": request["nonce"], "written_unix_ms": 1,
        // The script has followed the links to its folder, and so has the client.
        "dll_path": format!("Z:{}", fs::canonicalize(&client).expect("a file").display())
            .replace('/', "\\"),
        "dll_version": "0.1.0",
        "host_profile": "clancy", "protocol_version": 1, "server_state": "connected",
    });
    fs::create_dir_all(data.join("status")).expect("a folder");
    fs::write(data.join("status/sixm-client.json"), status.to_string()).expect("a file");
    wait(&shell, "the arrival", |app| {
        app.get_trip().leg == Leg::Arrived
    });

    fs::remove_file(&called).expect("a file");
    wait(&shell, "the end", |app| !app.get_is_travelling());
    assert_eq!(app.get_trouble().problem, Problem::None);
    assert!(!folder.join("cef").exists() && !data.join("cef").exists());
}

/// On Windows and Linux alike: the program of the layer is nothing that runs, and the copy of the
/// saves is there all the same, because it comes before the start.
#[test]
fn the_saves_are_copied_before_a_start_and_put_back_after_the_question() {
    use crate::screens::tests::{BIG, scroll, shoot};

    let folder = folder("saves");
    let root = folder.join("clancy");
    fs::create_dir_all(root.join("bin")).expect("folders");
    fs::write(root.join("bin/clancy.exe"), "").expect("a file");
    let (app, window) = open();
    let shell = Shell::new(&app, places(&folder));
    shell.look_into(root.clone());
    shell.finish_jobs();
    let install = shell.in_use().expect("a layer").2.install;
    fs::create_dir_all(&install).expect("folders");
    let client = common::dll("SixM", "0.1.0");
    fs::write(install.join("sixm-client.dll"), client).expect("a file");
    find_game(&app, &shell, &folder);
    let save = root.join("data/7952987A/saves/slot");
    fs::create_dir_all(save.parent().expect("a folder")).expect("folders");
    fs::write(&save, "first").expect("a file");
    assert!(!app.get_layer().keeps_no_copies);
    app.invoke_visited(Screen::Settings);
    assert!(app.get_saves().is_known);
    assert_eq!(app.get_saves().copies.row_count(), 0);

    let go = || {
        app.set_trouble(Trouble::default());
        app.invoke_connect("play.example.net:7".into());
        shell.finish_jobs();
        app.get_trouble().problem
    };
    let ask = |name| {
        app.set_ask(Ask::default());
        app.invoke_put_back(name);
        shell.finish_jobs();
        app.get_ask()
    };
    assert_eq!(go(), Problem::NotStarted);
    app.invoke_visited(Screen::Settings);
    let copy = app.get_saves().copies.row_data(0).expect("a copy");

    app.set_screen(Screen::Settings);
    // The dialog that says that this program did not start.
    app.set_trouble(Trouble::default());
    scroll(&window, 600.0, 400.0, -300.0);
    shoot(&window, "saves-settings", BIG);

    fs::write(&save, "ruined").expect("a file");
    let asked = ask(copy.name.clone());
    assert_eq!(asked.question, Question::PutBack);
    shoot(&window, "saves-question", BIG);
    assert_eq!(fs::read_to_string(&save).expect("a file"), "ruined");
    app.invoke_agreed(asked);
    shell.finish_jobs();
    assert_eq!(app.get_notice(), Notice::SavesPutBack);
    assert_eq!(fs::read_to_string(&save).expect("a file"), "first");
    assert_eq!(app.get_saves().copies.row_count(), 2, "what was there too");

    // The layer keeps them somewhere else now.
    fs::write(root.join("launcher.ini"), "data_dir = elsewhere\n").expect("a file");
    let asked = ask(copy.name);
    assert_eq!(asked.question, Question::PutBackElsewhere);
    assert!(asked.subject.contains("7952987A"), "{}", asked.subject);
    shoot(&window, "saves-question-elsewhere", BIG);
    app.set_ask(Ask::default());

    // Not found: the player is told before the start, and decides.
    fs::remove_file(folder.join("Games/MicrosoftGame.config")).expect("gone");
    assert_eq!(go(), Problem::NoSaves);
    shoot(&window, "saves-not-copied", BIG);
    app.invoke_retry();
    shell.finish_jobs();
    assert_eq!(app.get_trouble().problem, Problem::NotStarted);
}

/// A layer without a Linux version says so, and gets nothing.
#[test]
fn a_layer_of_windows_alone_says_so() {
    let folder = folder("windows-only");
    let root = folder.join("kelvaroq");
    for name in ["kelvaroq-cli.exe", "native/kelvaroq-engine.exe"] {
        let file = root.join(name);
        fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
        fs::write(file, "").expect("a file");
    }
    let (app, _window) = open();
    let mut places = places(&folder);
    places.environment.local_appdata = PathBuf::new();
    let shell = Shell::new(&app, places);
    shell.look_into(root);
    shell.finish_jobs();
    app.invoke_connect("play.example.net".into());
    assert_eq!(app.get_trouble().problem, Problem::NoLinuxVersion);
}

/// A launcher on Linux with PengVIn in the home folder, whose program is `script`, and a server that
/// offers its mod package.
#[cfg(unix)]
fn with_pengvin(app: &App, folder: &Path, script: &str, manifest: &str) -> (Rc<Shell>, PathBuf) {
    use std::os::unix::fs::PermissionsExt;

    let root = folder.join("home/.local/share/PengVIn");
    fs::create_dir_all(root.join("current")).expect("folders");
    fs::create_dir_all(root.join("versions")).expect("folders");
    let program = root.join("current/pengvin");
    fs::write(&program, script).expect("a script");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("may run");

    let mut places = places(folder);
    places.environment.local_appdata = PathBuf::new();
    let home = folder.join("home").to_string_lossy().into_owned();
    places.environment.variables.insert("HOME".to_owned(), home);
    places.ask = no_question;
    let files = [b"a library".to_vec(), b"a helper".to_vec(), manifest.into()];
    let server = Server::default();
    *server.pengvin.lock().expect("no panic") = Some(("0.3.0", files));
    server.offer(1, ("0.1.0", b"the client of Windows"), None);
    let (shell, _server) = served(app, places, server);
    shell.look_into(root.clone());
    shell.finish_jobs();
    (shell, root)
}

/// PengVIn takes the mod package, three files, and is started as it starts itself. Its program is a
/// stand-in script.
#[cfg(unix)]
#[test]
fn pengvin_gets_its_mod_and_a_start_brings_the_player_there() {
    let _turn = TURN.lock();
    let folder = folder("pengvin");
    let script = "#!/bin/sh\necho \"$@\" > called; echo \"$SIXM_LAUNCH\" >> called\n\
                  while [ -e called ]; do sleep 0.02; done\n";
    let (app, _window) = open();
    let manifest = "name = \"SixM\"\nversion = \"0.3.0\"\nenabled = true\n";
    let (shell, root) = with_pengvin(&app, &folder, script, manifest);
    let folders = shell.in_use().expect("a layer").2;
    assert_eq!(folders.install, root.join("mods/sixm"));
    let game = find_game(&app, &shell, &folder);
    let save = root.join("saves/7952987A/saves/slot");
    fs::create_dir_all(save.parent().expect("a folder")).expect("folders");
    fs::write(&save, "first").expect("a file");

    let called = root.join("called");
    let pending = folder.join("launch/pending.json");
    let go = || {
        app.set_trouble(Trouble::default());
        app.invoke_connect("play.example.net:7".into());
        wait(&shell, "the start", |app| app.get_trip().leg == Leg::Client);
        wait(&shell, "the call", |_| {
            fs::read_to_string(&called).is_ok_and(|it| it.lines().count() == 2)
        });
    };
    let report = |server_state: &str, error: Option<&str>| {
        let request = fs::read_to_string(&pending).expect("a file");
        let request: serde_json::Value = serde_json::from_str(&request).expect("JSON");
        let error = error.map(|code| serde_json::json!({ "code": code, "message": code }));
        // The process of the game is not the one that the launcher started.
        let status = serde_json::json!({
            "schema": 1, "phase": "in_game", "loader_state": "initialised", "pid": 40,
            "launch_nonce": request["nonce"], "written_unix_ms": 1,
            "dll_path": folders.library(), "dll_version": "0.3.0", "host_profile": "pengvin",
            "protocol_version": 1, "server_state": server_state, "last_error": error,
        });
        fs::create_dir_all(folder.join("status")).expect("a folder");
        fs::write(folder.join("status/sixm-client.json"), status.to_string()).expect("a file");
    };

    go();
    assert_eq!(app.get_versions().client.value, "0.3.0");
    assert!(folders.library().is_file() && folders.install.join("sixm-net-helper").is_file());
    let call = fs::read_to_string(&called).expect("a file");
    let games = game.parent().expect("a folder").display();
    assert_eq!(call, format!("run --game {games}\n{}\n", pending.display()));
    report("connected", None);
    wait(&shell, "the arrival", |app| {
        app.get_trip().leg == Leg::Arrived
    });
    fs::remove_file(&called).expect("a file");
    wait(&shell, "the end", |app| !app.get_is_travelling());
    assert_eq!(app.get_trouble().problem, Problem::None);
    // The client holds no saves on PengVIn: this copy is all there is.
    fs::write(&save, "ruined").expect("a file");
    app.invoke_visited(Screen::Settings);
    let copy = app.get_saves().copies.row_data(0).expect("a copy");
    app.invoke_put_back(copy.name);
    shell.finish_jobs();
    assert_eq!(app.get_ask().question, Question::PutBack);
    app.invoke_agreed(app.get_ask());
    app.set_ask(Ask::default());
    shell.finish_jobs();
    assert_eq!(app.get_notice(), Notice::SavesPutBack);
    assert_eq!(fs::read_to_string(&save).expect("a file"), "first");

    // Switched off by the player: a start through SixM switches it on, and says so.
    let theirs = folders.install.join("mod.toml");
    fs::write(&theirs, manifest.replace("true", "false")).expect("a file");
    go();
    assert_eq!(app.get_notice(), Notice::ModSwitchedOn);
    assert!(
        fs::read_to_string(&theirs)
            .expect("a file")
            .contains("enabled = true")
    );
    report("none", Some("launch-too-old"));
    wait(&shell, "the word", |app| {
        app.get_trouble().problem != Problem::None
    });
    assert_eq!(app.get_trouble().problem, Problem::LaunchTooOld);
    fs::remove_file(&called).expect("a file");

    // It ends, and its word has no number of this start, as from a mod that could not read where to
    // go: what to check, where, and that word.
    go();
    fs::remove_file(&called).expect("a file");
    report("none", Some("launch-unreadable"));
    let told = folder.join("status/sixm-client.json");
    let mut status: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&told).expect("a file")).expect("JSON");
    status
        .as_object_mut()
        .expect("a table")
        .remove("launch_nonce");
    fs::write(&told, status.to_string()).expect("a file");
    wait(&shell, "the end", |app| {
        app.get_trouble().problem != Problem::None
    });
    let trouble = app.get_trouble();
    assert_eq!(trouble.problem, Problem::ModNotLoaded);
    assert!(
        trouble
            .details
            .contains(&*root.join("mods").to_string_lossy())
    );
    assert!(
        trouble
            .details
            .contains(&*folder.join("launch").to_string_lossy())
    );
    assert!(trouble.details.contains("launch-unreadable"));

    // A config that cannot be read: nobody knows where the saves are, and the player decides.
    let config = folder.join("home/.config/PengVIn/config.toml");
    fs::create_dir_all(config.parent().expect("a folder")).expect("folders");
    fs::write(&config, "paths = [").expect("a file");
    app.set_trouble(Trouble::default());
    app.invoke_connect("play.example.net:7".into());
    shell.finish_jobs();
    assert_eq!(app.get_trouble().problem, Problem::NoSaves);
    assert!(!called.exists(), "nothing has started");
    app.invoke_retry();
    wait(&shell, "the call", |_| called.exists());
    fs::remove_file(&called).expect("a file");
    wait(&shell, "the end", |app| !app.get_is_travelling());
    fs::remove_file(&config).expect("gone");

    app.set_trouble(Trouble::default());
    app.invoke_take_away();
    app.invoke_agreed(app.get_ask());
    shell.finish_jobs();
    assert!(!folders.install.exists());
}

/// `pengvin run` starts the game in a group of its own, and here the game does not end when asked.
#[cfg(target_os = "linux")]
#[test]
fn cancel_ends_the_game_of_pengvin_while_the_window_answers() {
    let _turn = TURN.lock();
    let folder = folder("pengvin-cancel");
    let script = "#!/bin/sh\n\
                  setsid sh -c 'trap \"\" TERM; echo $$ >> games; while :; do sleep 0.02; done' &\n\
                  wait\n";
    let (app, _window) = open();
    let (shell, root) = with_pengvin(&app, &folder, script, "enabled = true\n");
    find_game(&app, &shell, &folder);
    let games = || {
        let text = fs::read_to_string(root.join("games")).unwrap_or_default();
        text.lines().map(str::to_owned).collect::<Vec<_>>()
    };
    let runs = |pid: &str| Path::new("/proc").join(pid).join("exe").exists();
    let start = |count: usize| {
        app.invoke_connect("play.example.net:7".into());
        wait(&shell, "the game", |_| games().len() == count);
        games()[count - 1].clone()
    };

    let first = start(1);
    app.invoke_cancel_trip();
    assert!(!app.get_is_travelling());
    assert!(runs(&first), "the window did not wait for the end");
    // The next start does.
    let second = start(2);
    assert!(!runs(&first), "it was gone before the next one started");

    // Somewhere else while the game runs: the same, through the question.
    app.invoke_connect("other.example.net:7".into());
    assert_eq!(app.get_ask().question, Question::Restart);
    app.invoke_agreed(app.get_ask());
    wait(&shell, "the third game", |_| games().len() == 3);
    assert!(!runs(&second));

    // What closing the launcher waits for.
    app.invoke_cancel_trip();
    trip::wait_for_end(&shell.ending);
    assert!(!runs(&games()[2]));
}

/// A channel without a client for PengVIn says so, and nothing is downloaded.
#[test]
fn a_channel_without_a_client_for_pengvin_says_so() {
    let folder = folder("pengvin-none");
    let root = folder.join("PengVIn");
    fs::create_dir_all(root.join("current")).expect("folders");
    fs::create_dir_all(root.join("versions")).expect("folders");
    fs::write(root.join("current/pengvin"), "").expect("a file");
    let (app, _window) = open();
    let mut places = places(&folder);
    places.environment.local_appdata = PathBuf::new();
    let server = Server::offering(1, ("0.1.0", b"the client of Windows"), None);
    let (shell, server) = served(&app, places, server);
    shell.look_into(root.clone());
    shell.finish_jobs();
    app.invoke_update();
    shell.finish_jobs();
    let trouble = app.get_trouble();
    assert_eq!(trouble.problem, Problem::NoClientOffered);
    assert!(trouble.details.contains("no client"), "{}", trouble.details);
    assert!(!root.join("mods").exists() && !folder.join("updates/client-0.1.0.bin").exists());
    assert!(server.requests() > 0, "the manifest says so");
}

/// The client waits for the user to confirm the key of the server.
#[cfg(unix)]
#[test]
fn a_new_server_is_trusted_only_after_the_question() {
    let _turn = TURN.lock();
    let folder = folder("trust");
    let (app, _window) = open();
    let (shell, root) = with_client(&app, &folder);
    plays(&root, "exec sleep 20");
    let key = "0123abcd".repeat(8);
    let servers = folder.join("servers.txt");
    let start = || {
        app.invoke_connect("play.example.net:7".into());
        wait(&shell, "the start", |app| app.get_trip().leg == Leg::Client);
        let install = shell.in_use().expect("a layer").2.install;
        let pid = shell.state().journey.as_ref().expect("a journey").pid();
        let status = serde_json::json!({
            "schema": 1, "phase": "in_game", "loader_state": "initialised", "pid": pid,
            "written_unix_ms": 1, "dll_path": install.join("sixm-client.dll"),
            "dll_version": "0.1.0", "host_profile": "larp-amd", "protocol_version": 1,
            "server_state": "refused",
            "last_error": { "code": "new-server", "message": "new", "fingerprint": key },
        });
        let file = folder.join("status").join("sixm-client.json");
        fs::create_dir_all(folder.join("status")).expect("a folder");
        fs::write(file, status.to_string()).expect("a file");
        wait(&shell, "the question", |app| {
            app.get_ask().question == Question::Trust
        });
    };

    start();
    let ask = app.get_ask();
    assert!(
        ask.subject
            .starts_with("play.example.net:7\n0123abcd 0123abcd")
    );
    assert!(!servers.exists());
    // No is no, and the game ends.
    app.invoke_declined(ask);
    app.set_ask(Ask::default());
    assert!(shell.state().journey.is_none() && !servers.exists());

    start();
    app.invoke_agreed(app.get_ask());
    app.set_ask(Ask::default());
    let known = fs::read_to_string(&servers).expect("a file");
    assert!(known.starts_with(&format!("play.example.net 7 {key} ")));
    // The client needs a moment to see it, and nobody is asked twice.
    shell.look_at_journey();
    assert_eq!(app.get_ask().question, Question::None);
    assert!(shell.state().journey.is_some());
    app.invoke_cancel_trip();
}

#[cfg(unix)]
#[test]
fn what_the_layer_prints_is_shown_and_goes_into_the_report() {
    let _turn = TURN.lock();
    let folder = folder("printed");
    let (app, _window) = open();
    let (shell, root) = with_client(&app, &folder);
    plays(&root, "echo 'token=abc'; echo 'no such option' >&2");
    app.invoke_connect("play.example.net".into());
    wait(&shell, "the end", |app| {
        app.get_trouble().problem != Problem::None
    });
    let details = app.get_trouble().details;
    assert!(details.ends_with("token=abc\nno such option"), "{details}");

    app.set_trouble(Trouble::default());
    app.invoke_prepare_report();
    shell.finish_jobs();
    app.invoke_write_report();
    shell.finish_jobs();
    let zip = fs::File::open(app.get_report_written().as_str()).expect("a report");
    let mut zip = zip::ZipArchive::new(zip).expect("a zip");
    let name = zip
        .file_names()
        .filter_map(Result::ok)
        .find(|it| it.starts_with("layer/start-"))
        .expect("the output of the start")
        .into_owned();
    let mut text = String::new();
    let mut entry = zip.by_name(&name).expect("listed");
    std::io::Read::read_to_string(&mut entry, &mut text).expect("text");
    assert_eq!(text, "token=<redacted>\nno such option\n");
}

#[cfg(unix)]
#[test]
fn a_layer_that_ends_without_a_word_is_explained() {
    let _turn = TURN.lock();
    let folder = folder("silent");
    let (app, _window) = open();
    let (shell, root) = with_client(&app, &folder);
    plays(&root, "echo 'no such option' >> play.log");
    app.invoke_connect("play.example.net".into());
    wait(&shell, "the end", |app| {
        app.get_trouble().problem != Problem::None
    });
    let trouble = app.get_trouble();
    assert_eq!(trouble.problem, Problem::DidNotLoad);
    let folders = shell.in_use().expect("a layer").2.folders;
    for folder in &folders {
        assert!(
            trouble.details.contains(&*folder.to_string_lossy()),
            "{}",
            trouble.details
        );
    }
    assert!(trouble.details.contains("LARP_NO_MODS="));
    assert!(
        trouble.details.ends_with("no such option"),
        "{}",
        trouble.details
    );
    assert!(app.get_can_retry());

    // The second try is one.
    plays(&root, "exec sleep 20");
    app.set_trouble(Trouble::default());
    app.invoke_retry();
    wait(&shell, "the start", |app| app.get_trip().leg == Leg::Client);
    // Turning back ends what the launcher started.
    app.invoke_cancel_trip();
    assert!(shell.state().journey.is_none());
    assert!(!app.get_is_travelling());
    assert_eq!(app.get_screen(), Screen::Home);
}

#[cfg(unix)]
#[test]
fn a_switch_that_turns_mods_off_is_said_and_never_changed() {
    let _turn = TURN.lock();
    let folder = folder("switch");
    let (app, _window) = open();
    let _found = with_client(&app, &folder);
    let mut places = places(&folder);
    let switch = ("LARP_NO_MODS".to_owned(), "1".to_owned());
    places.environment.variables.extend([switch]);
    let shell = Shell::new(&app, places);
    plays(&shell.in_use().expect("a layer").1, "exec sleep 20");
    app.invoke_connect("play.example.net".into());
    shell.finish_jobs();
    let trouble = app.get_trouble();
    assert_eq!(
        (trouble.problem, &*trouble.details),
        (Problem::ModsOff, "LARP_NO_MODS=1")
    );
    app.set_trouble(Trouble::default());
    app.invoke_retry();
    wait(&shell, "the start", |app| app.get_trip().leg == Leg::Client);
    app.invoke_cancel_trip();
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
    assert!(app.get_waits().report);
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
    assert!(app.get_waits().writing);
    shell.finish_jobs();
    assert_eq!(app.get_waits(), Waits::default());
    let written = PathBuf::from(app.get_report_written().as_str());
    assert!(
        written.starts_with(&exports) && written.is_file(),
        "{written:?}"
    );
    assert_eq!(app.get_report().row_count(), 0);
}

#[test]
fn a_job_that_dies_leaves_no_button_waiting() {
    let folder = folder("dies");
    let (app, _window) = open();
    let shell = Shell::new(&app, places(&folder));
    shell.wait(|it| it.report = true);
    shell.work(|| panic!("on purpose"), |_, ()| {});
    shell.finish_jobs();
    assert_eq!(app.get_waits(), Waits::default());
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

#[test]
fn a_link_from_another_launcher_is_a_question_and_waits_for_its_turn() {
    let folder = folder("links");
    let (app, _window) = open();
    let shell = Shell::new(&app, places(&folder));
    let send = |link| sixm_layers::links::forward(&folder, link).expect("sent");
    app.invoke_take_away();
    send("sixm://play.example.net:7");
    shell.look_for_link();
    assert_eq!(
        app.get_ask().question,
        Question::TakeAway,
        "no swap under the pointer"
    );
    app.set_ask(Ask::default());
    shell.look_for_link();
    let ask = app.get_ask();
    assert_eq!(
        (ask.question, &*ask.subject),
        (Question::Link, "play.example.net:7")
    );
    assert!(!app.get_is_travelling(), "nothing starts by itself");
    app.set_ask(Ask::default());

    send("sixm://play.example.net?x=1");
    shell.look_for_link();
    assert_eq!(app.get_trouble().problem, Problem::BadAddress);
    app.set_trouble(Trouble::default());
    send("");
    shell.look_for_link();
    assert_eq!(
        app.get_ask().question,
        Question::None,
        "it only comes forward"
    );
}
