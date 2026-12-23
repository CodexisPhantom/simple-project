//! SixM Launcher: the program a player installs (launcher.md, ADR-0011).
//!
//! # Owns
//! The window (`ui/`), the command line, and the wiring from what a user does to what `sixm-layers`
//! decides.
//!
//! # Must not
//! Hold a rule about layers, files or addresses: those are in `sixm-layers`, with their tests.
//! Ask for administrator rights, or run SixM code: that happens in the game only.
//!
//! # Depends on
//! `sixm-layers` with its feature `install`, `sixm-common` for logs and folders, `sixm-proto` for the
//! usual port, `slint` for the window.
//!
//! # Entry points
//! `main`.
// A release build has no console window beside its own.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod args;
mod config;
mod error;
mod screens;
mod ui;
mod wiring;

use std::process::ExitCode;

use sixm_common::{LogSettings, Role};

use crate::args::Start;

fn main() -> ExitCode {
    sixm_telemetry::crash::panic_hook::install(Role::Launcher);
    let start = match args::parse(std::env::args_os().skip(1)) {
        Ok(start) => start,
        Err(error) => {
            eprint!("error: {error}\n\n{}", args::USAGE);
            return ExitCode::from(2);
        }
    };
    let link = match start {
        Start::Version => {
            println!("sixm-launcher {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Start::Help => {
            print!("{}", args::USAGE);
            return ExitCode::SUCCESS;
        }
        Start::Window { link } => link,
    };
    // Without a log there is still a launcher.
    let log = sixm_common::logging::init(Role::Launcher, &LogSettings::default());
    if let Err(error) = &log {
        eprintln!("warning: no log: {error}");
    }
    match wiring::run(link) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "the launcher ends");
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
