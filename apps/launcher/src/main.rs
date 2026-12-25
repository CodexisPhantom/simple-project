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
mod scenery;
mod screens;
mod ui;
mod update_apply;
mod wiring;

use std::path::Path;
use std::process::ExitCode;

use sixm_common::{LogSettings, Role};
use sixm_layers::links;
use sixm_layers::process::Instance;

use crate::args::Start;

fn main() -> ExitCode {
    // Asked once, here: after another file is put over a program of Linux that runs, the answer is
    // the old path with " (deleted)" behind it.
    let program = std::env::current_exe().ok();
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
        // Before there is a log or a window: this is the old launcher in the way of the new one.
        Start::Apply(swap) => {
            return match swap.run() {
                Ok(()) => ExitCode::SUCCESS,
                Err(reason) => {
                    eprintln!("error: {reason}");
                    ExitCode::FAILURE
                }
            };
        }
        Start::Window { link } => link,
    };
    // Without a log there is still a launcher.
    let log = sixm_common::logging::init(Role::Launcher, &LogSettings::default());
    if let Err(error) = &log {
        eprintln!("warning: no log: {error}");
    }
    let folder = sixm_telemetry::paths::data_dir(Role::Launcher);
    // Held until the end. Without a folder for it there may be two, which is better than none.
    let place = Instance::acquire(&folder);
    if matches!(place, Ok(None)) {
        return hand_over(&folder, &link.unwrap_or_default());
    }
    #[cfg(unix)]
    if let Some(program) = &program {
        update_apply::forget_old(program);
    }
    match wiring::run(link.as_deref(), program) {
        Ok(()) => {
            // A new launcher takes this process over, and what is not written by then is lost.
            drop(log);
            match update_apply::finish() {
                Ok(()) => ExitCode::SUCCESS,
                Err(reason) => {
                    eprintln!("error: {reason}");
                    ExitCode::FAILURE
                }
            }
        }
        Err(error) => {
            tracing::error!(%error, "the launcher ends");
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

/// The launcher that runs already gets the link, and comes forward.
fn hand_over(folder: &Path, link: &str) -> ExitCode {
    match links::forward(folder, link) {
        Ok(()) => {
            tracing::info!("another launcher runs, and has it from here");
            ExitCode::SUCCESS
        }
        Err(error) => {
            tracing::error!(%error, "another launcher runs and cannot be reached");
            ExitCode::FAILURE
        }
    }
}
