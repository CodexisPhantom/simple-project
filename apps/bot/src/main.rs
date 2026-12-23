//! SixM bot: a headless client driven by a fake game.
//!
//! # Owns
//! A client process with no game, used by the MVP exit test, the load tests and the headless
//! resource tests (D1, D18). `--load-test` also starts the server, and runs all of its bots here.
//!
//! # Must not
//! Contain game-specific code beyond the fake game.
//! Hold logic worth sharing; that lives in the core crates.
//!
//! # Depends on
//! `sixm-game-api` for the fake game, `sixm-net` for the connection and the handshake (and, behind
//! the opt-in `spike` feature, the M1 spike 6 probe and echo listener), `sixm-sync` for what a
//! client knows of the server's world, `sixm-proto` for the messages, `sixm-common` for ids and
//! logging, `sixm-telemetry` for the clock and the position log, `sixm-world` for the digest of a
//! replay.
//!
//! # Entry points
//! `main`. The summary is one line per bot on stdout, and the exit code says how it went:
//!
//! - 0: every bot stayed for the whole duration, or a replay did what was recorded.
//! - 1: one did not, a file could not be used, or a load test ended before its last step.
//! - 2: the command line is wrong.
//! - 3: the recording to replay has another file format.
//! - 4: it speaks another protocol.

mod args;
mod bot;
mod capture;
mod live;
mod loadtest;
mod play;
mod ram;
mod replay;
mod report;
mod run;
mod scenario;

use std::path::Path;
use std::process::ExitCode;

use sixm_common::Role;
use sixm_common::logging::{self, LogSettings};
use sixm_net::NetError;
use tokio::runtime::Builder;

use crate::args::{Mode, Options, USAGE};
use crate::run::RunError;

/// Plays, and prints the report of each bot.
fn played(options: &Options) -> ExitCode {
    let mut code = ExitCode::SUCCESS;
    for played in play::play(options) {
        // Of one bot it was told by who started it.
        let name = match options.bots {
            1 => String::new(),
            _ => format!("name={} ", played.name),
        };
        match played.result {
            Ok(report) => println!("{name}{report}"),
            Err(error) => {
                eprintln!("error: {name}{error}");
                code = ExitCode::from(1);
            }
        }
    }
    code
}

/// Replays a recording, and prints the report and what differs.
fn replayed(path: &Path, allows_inexact: bool) -> ExitCode {
    let runtime = Builder::new_current_thread().enable_time().build();
    let result = match runtime {
        Ok(runtime) => runtime.block_on(replay::replay(path, allows_inexact)),
        Err(error) => Err(RunError::from(NetError::from(error)).into()),
    };
    let report = match result {
        Ok(report) => report,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(error.exit_code());
        }
    };
    println!("{report}");
    let changed = report.replay.as_ref().and_then(|it| it.changed.as_ref());
    if let Some(changed) = changed {
        eprintln!("note: not the digest that was there before: {changed}");
    }
    // An inexact replay differs because of what is missing.
    let replayed = report.replay.filter(|replayed| replayed.is_exact);
    let first = replayed.and_then(|replayed| replayed.outcome.first);
    match first {
        Some(divergence) => {
            eprintln!("error: not what was recorded: {divergence}");
            ExitCode::from(1)
        }
        None => ExitCode::SUCCESS,
    }
}

fn main() -> ExitCode {
    sixm_telemetry::crash::panic_hook::install(Role::Bot);
    let mode = match args::parse(std::env::args_os().skip(1)) {
        Ok(mode) => mode,
        Err(error) => {
            eprintln!("error: {error}");
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match mode {
        Mode::Help => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Mode::Play(options) => with_logs(None, || played(&options)),
        // What one bot has to say is said by hundreds.
        Mode::LoadTest(test) => with_logs(Some("error"), || loadtest::run(&test)),
        Mode::Replay {
            path,
            allows_inexact,
        } => with_logs(None, || replayed(&path, allows_inexact)),
        #[cfg(feature = "spike")]
        Mode::SpikeListen(addr) => match sixm_net::probe::run_echo_server_blocking(addr) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("error: spike6 listen on {addr} failed: {error}");
                ExitCode::from(1)
            }
        },
        #[cfg(feature = "spike")]
        Mode::SpikeProbe(target) => run_spike_probe(target),
    }
}

fn with_logs(filter: Option<&str>, run: impl FnOnce() -> ExitCode) -> ExitCode {
    // The console only: a load test starts hundreds of bots (observability.md §2.1).
    let mut settings = LogSettings {
        file: false,
        ..LogSettings::default()
    };
    if let Some(filter) = filter {
        settings.filter = Some(filter.to_owned());
    }
    match logging::init(Role::Bot, &settings) {
        Ok(_guard) => run(),
        Err(error) => {
            eprintln!("error: failed to initialise logging: {error}");
            ExitCode::from(1)
        }
    }
}

#[cfg(feature = "spike")]
fn run_spike_probe(target: std::net::SocketAddr) -> ExitCode {
    println!(
        "spike6 probe starting target={target} duration_s={} hz={}",
        sixm_net::probe::PROBE_DURATION.as_secs(),
        sixm_net::probe::PROBE_RATE_HZ
    );
    let report = sixm_net::probe::run_probe_blocking(target, sixm_net::probe::PROBE_DURATION);
    println!("{}", report.summary());
    if report.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}
