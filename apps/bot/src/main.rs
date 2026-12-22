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
//! logging, `sixm-telemetry` for the clock and the position log.
//!
//! # Entry points
//! `main`. The exit code is 0 when the bot stayed for the whole duration, 1 when it did not and 2
//! for a wrong command line; the summary is one line on stdout.

mod args;
mod bot;
mod clock;
mod report;
mod run;
mod scenario;

use std::process::ExitCode;
use std::sync::Arc;

use sixm_common::Role;
use sixm_common::logging::{self, LogSettings};
use sixm_net::{CertificateVerifier, NetConfig, NetError, QuinnTransport};
use sixm_telemetry::SystemClock;

use crate::args::{Mode, Options, USAGE};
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

fn play(options: &Options) -> Result<Report, RunError> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .map_err(NetError::from)?;
    runtime.block_on(async {
        let transport = QuinnTransport::client(NetConfig::default(), Arc::new(AnyCertificate))?;
        run::run(&transport, options, Arc::new(SystemClock)).await
    })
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
        Mode::Play(options) => {
            // The console only: a load test starts hundreds of bots (observability.md §2.1).
            let settings = LogSettings {
                file: false,
                ..LogSettings::default()
            };
            let _guard = match logging::init(Role::Bot, &settings) {
                Ok(guard) => guard,
                Err(error) => {
                    eprintln!("error: failed to initialise logging: {error}");
                    return ExitCode::from(1);
                }
            };
            match play(&options) {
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
