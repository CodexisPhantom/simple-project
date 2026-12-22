//! SixM bot: a headless client driven by a fake game.
//!
//! # Owns
//! A client process with no game, used by the MVP exit test, the load tests and the headless
//! resource tests (D1, D18).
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
//! `main`. The summary is one line on stdout, and the exit code says how it went:
//!
//! - 0: the bot stayed for the whole duration, or a replay did what was recorded.
//! - 1: it did not, or a file could not be used.
//! - 2: the command line is wrong.
//! - 3: the recording to replay has another file format.
//! - 4: it speaks another protocol.

mod args;
mod bot;
mod capture;
mod live;
mod replay;
mod report;
mod run;
mod scenario;

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use sixm_common::Role;
use sixm_common::logging::{self, LogSettings};
use sixm_net::record::Recording;
use sixm_net::sim::{LinkConfig, SimConfig, SimTransport};
use sixm_net::{CertificateVerifier, NetConfig, NetError, QuinnTransport};
use sixm_telemetry::SystemClock;
use tokio::runtime::Builder;

use crate::args::{Mode, Options, USAGE};
use crate::live::LiveDriver;
use crate::report::Report;
use crate::run::RunError;

/// A developer-mode server makes a certificate for each run, and a bot has nothing to protect: it
/// sends no credential.
struct AnyCertificate;

impl CertificateVerifier for AnyCertificate {
    fn verify(&self, _: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

/// Plays against a server.
fn play(options: &Options) -> Result<Report, RunError> {
    let runtime = Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .map_err(NetError::from)?;
    let record = options.record.as_deref();
    let recording = record
        .map(|path| capture::start(path, options))
        .transpose()?;
    let recorder = recording.as_ref().map(Recording::handle);
    let mut driver = LiveDriver::new(recorder.clone());
    let played = runtime.block_on(async {
        let quic = QuinnTransport::client(NetConfig::default(), Arc::new(AnyCertificate))?;
        let mut transport = SimTransport::new(quic, options.link, Arc::new(SystemClock));
        if let Some(recorder) = recorder {
            transport = transport.with_recorder(recorder);
        }
        run::run(&transport, &mut driver, options).await
    });
    let recorded = recording.map(capture::finish);
    let mut report = played?;
    tracing::info!(stats = ?report.counts.slowest_frame, "the slowest frame");
    report.jitter = Some(driver.jitter);
    let does_something = |link: &SimConfig| [link.up, link.down] != [LinkConfig::default(); 2];
    report.link = Some(options.link).filter(does_something);
    report.recorded = recorded;
    Ok(report)
}

/// Prints the report of a run.
fn played(result: Result<Report, RunError>) -> ExitCode {
    match result {
        Ok(report) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(1)
        }
    }
}

/// Replays a recording, and prints the report and what differs.
fn replayed(path: &Path) -> ExitCode {
    let runtime = Builder::new_current_thread().enable_time().build();
    let result = match runtime {
        Ok(runtime) => runtime.block_on(replay::replay(path)),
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
    let first = report.replay.and_then(|replayed| replayed.outcome.first);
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
        Mode::Play(options) => with_logs(|| played(play(&options))),
        Mode::Replay(path) => with_logs(|| replayed(&path)),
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

fn with_logs(run: impl FnOnce() -> ExitCode) -> ExitCode {
    // The console only: a load test starts hundreds of bots (observability.md §2.1).
    let settings = LogSettings {
        file: false,
        ..LogSettings::default()
    };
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
