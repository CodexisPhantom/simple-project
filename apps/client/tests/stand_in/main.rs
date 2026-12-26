//! The real `sixm_client.dll` in a stand-in game (#542), with the real server and a bot as the second
//! player. It shows that the parts run together. It says nothing about the real game.
//!
//! Needs the server and the bot next to the client: `cargo test --workspace` builds them.
#![cfg(all(windows, target_env = "msvc", target_arch = "x86_64"))]

mod game;

use std::fs;
use std::io::{BufRead, BufReader};
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use semver::Version;
use serde_json::Value;
use sixm_layers::target::ConnectOrigin;
use sixm_layers::{Channel, LaunchRequest, handoff};
use sixm_telemetry::position_log::read_position_log;

use game::{RADIUS, SPAWN};

/// Set for the process that is the game, to the folder of the run.
const GAME: &str = "SIXM_STAND_IN";
/// And to the client it loads.
const CLIENT: &str = "SIXM_STAND_IN_CLIENT";
/// Metres to the east of the spawn point, where the server puts a car.
const CAR_EAST: f32 = 20.0;

#[test]
fn game() {
    let Some(folder) = std::env::var_os(GAME) else {
        return; // Only the other test starts it.
    };
    let client = std::env::var_os(CLIENT).expect("the client");
    game::run(Path::new(&folder), Path::new(&client));
}

/// A process that does not outlive the test.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The folder of a run. A run that fails prints what its programs logged.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        if thread::panicking() {
            print_files(&self.0);
        } else {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

fn print_files(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            print_files(&path);
        } else if path
            .extension()
            .is_some_and(|it| it == "log" || it == "json")
        {
            let text = fs::read_to_string(&path).unwrap_or_default();
            println!("=== {}\n{text}", path.display());
        }
    }
}

fn wait_for(what: &str, mut is_there: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !is_there() {
        assert!(Instant::now() < end, "{what} did not happen");
        thread::sleep(Duration::from_millis(100));
    }
}

fn read_json(file: &Path) -> Value {
    let text = fs::read_to_string(file).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

fn positions(path: &Value) -> Vec<[f32; 3]> {
    serde_json::from_value(path.clone()).expect("positions")
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    let [x, y, z] = std::array::from_fn(|axis| a[axis] - b[axis]);
    x.hypot(y).hypot(z)
}

/// Every one of `seen` is within `limit` metres of a place in `was`.
fn assert_on_path(seen: &[[f32; 3]], was: &[[f32; 3]], limit: f32) {
    for &at in seen {
        let off = was.iter().map(|&other| distance(at, other));
        let off = off.fold(f32::MAX, f32::min);
        assert!(off <= limit, "{at:?} is {off} m from anywhere it was");
    }
}

fn spread(path: &[[f32; 3]]) -> f32 {
    let from = path.first().copied().unwrap_or_default();
    path.iter()
        .map(|&at| distance(from, at))
        .fold(0.0, f32::max)
}

/// Starts the server, and gives its fingerprint too.
fn start_server(folder: &Path, server: &Path, port: u16) -> (Running, String) {
    let [x, y, z] = SPAWN;
    let config = format!(
        "[net]\nbind = \"127.0.0.1:{port}\"\nrequire_same_build = false\n\
         spawn_position = [{x}, {y}, {z}]\n\n\
         [[spawn]]\nkind = \"vehicle\"\nmodel = \"sultan\"\nposition = [{}, {y}, {z}]\n",
        x + CAR_EAST,
    );
    fs::write(folder.join("config.toml"), config).expect("a config");
    let mut server = Command::new(server)
        .arg("--config")
        .arg(folder.join("config.toml"))
        .env("SIXM_LOG_DIR", folder.join("server-logs"))
        .env("SIXM_LOG_CONSOLE", "0")
        // Kept open: the console of the server ends with its input.
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the server runs");
    let output = BufReader::new(server.stdout.take().expect("its output"));
    let server = Running(server);
    let mut lines = output.lines();
    let first = lines.next().expect("a line").expect("text");
    let fingerprint = first.strip_prefix("server fingerprint: sha256:");
    let fingerprint = fingerprint.unwrap_or_else(|| panic!("{first}")).to_owned();
    // Or its output fills up and it waits.
    thread::spawn(move || lines.for_each(drop));
    (server, fingerprint)
}

#[test]
fn the_client_in_a_stand_in_game_joins_and_sees_another_player() {
    let test = std::env::current_exe().expect("a path");
    let client = test.with_file_name("sixm_client.dll");
    let programs = test
        .parent()
        .and_then(Path::parent)
        .expect("a target folder");
    let [server, bot] = ["sixm-server.exe", "sixm-bot.exe"].map(|name| programs.join(name));
    for file in [&client, &server, &bot] {
        assert!(
            file.exists(),
            "{file:?} is not built: cargo build --workspace"
        );
    }

    let folder = std::env::temp_dir().join(format!("sixm-stand-in-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).expect("a folder");
    let folder = Folder(folder);
    let dir = &folder.0;

    // The socket has to be gone before the server takes its port.
    let free = UdpSocket::bind("127.0.0.1:0").and_then(|it| it.local_addr());
    let port = free.expect("a port").port();
    let (_server, fingerprint) = start_server(dir, &server, port);

    // As the launcher does, after the player confirmed the new server.
    let known = format!("127.0.0.1 {port} {fingerprint} 0\n");
    fs::create_dir_all(dir.join("SixM")).expect("a folder");
    fs::write(dir.join("SixM").join("servers.txt"), known).expect("the known servers");
    let launch = LaunchRequest::new(
        format!("127.0.0.1:{port}").parse().expect("an address"),
        ConnectOrigin::Field,
        Channel::Stable,
        Version::new(0, 1, 0),
        SystemTime::now(),
    );
    let launch = handoff::write_pending(&launch, &dir.join("launch")).expect("a launch file");

    // The name makes it a game image, as the copy a layer maps.
    let image = dir.join("larp-image-standin.exe");
    fs::copy(&test, &image).expect("a copy of this program");
    let game = Command::new(&image)
        .args(["--exact", "game", "--nocapture"])
        .env(GAME, dir)
        .env(CLIENT, &client)
        .env("LOCALAPPDATA", dir)
        .env("SIXM_LAUNCH", &launch)
        .env("SIXM_BUILD_DATA", dir.join("builds"))
        .spawn()
        .expect("the game starts");
    let mut game = Running(game);

    let status = dir.join("SixM").join("status").join("sixm-client.json");
    wait_for("the client joins", || {
        let ended = game.0.try_wait().expect("the game");
        assert!(ended.is_none(), "the game ended: {ended:?}");
        read_json(&status)["server_state"] == "connected"
    });
    let said = read_json(&status);
    assert_eq!(said["phase"], "in_game", "{said}");
    assert_eq!(said["last_error"], Value::Null, "{said}");

    let observer = dir.join("observer.plog");
    let walked = Command::new(&bot)
        .args(["--server", &format!("127.0.0.1:{port}")])
        .args(["--scenario", "walk", "--duration", "10s", "--name", "bot"])
        .arg("--observer-log")
        .arg(&observer)
        .env("SIXM_LOG_DIR", dir.join("bot-logs"))
        .env("SIXM_LOG_CONSOLE", "0")
        .status()
        .expect("the bot runs");
    assert!(walked.success(), "the bot: {walked}");
    // What the server says about its leaving has to arrive.
    thread::sleep(Duration::from_secs(3));
    fs::write(dir.join("stop"), "").expect("written");
    wait_for("the game ends", || {
        game.0.try_wait().expect("the game").is_some()
    });
    let report = read_json(&dir.join("report.json"));

    // What the client did in the game: the car of the server and the ped of the bot.
    let remote = report["remote"].as_array().expect("entities");
    let of = |is_vehicle: bool| {
        let mut found = remote.iter().filter(|it| it["vehicle"] == is_vehicle);
        let one = found.next().unwrap_or_else(|| panic!("none in {report}"));
        assert_eq!(found.count(), 0, "more than one: {report}");
        one
    };
    let car = of(true);
    let car_at = [SPAWN[0] + CAR_EAST, SPAWN[1], SPAWN[2]];
    assert_on_path(&positions(&car["path"]), &[car_at], 0.5);
    let ped = of(false);
    assert_eq!(ped["model"], "0x6b13b6b43f959856", "{ped}");
    assert_eq!(ped["deleted"], true, "the bot has left");
    let ped = positions(&ped["path"]);
    assert!(spread(&ped) > 3.0, "it hardly moved: {} m", spread(&ped));
    for &at in &ped {
        assert!(distance(at, SPAWN) < 2.0 * RADIUS + 5.0, "far off: {at:?}");
    }
    assert_eq!(
        (&report["pinned"], &report["tasks"]),
        (&0.into(), &0.into())
    );
    assert_eq!(report["refused_tasks"], 0);

    // What the bot saw of the player of the game, against where that one was: D1 on foot.
    let own = positions(&report["own"]);
    assert!(spread(&own) > 3.0, "the player did not walk: {own:?}");
    let seen: Vec<[f32; 3]> = read_position_log(&observer)
        .expect("a log")
        .samples()
        .map(|sample| sample.position)
        .filter(|at| at[0] < SPAWN[0] + CAR_EAST / 2.0)
        .collect();
    assert!(seen.len() > 100, "seen {} times", seen.len());
    assert!(spread(&seen) > 3.0, "it was not seen to move");
    assert_on_path(&seen, &own, 0.5);
}
