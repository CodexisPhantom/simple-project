//! SixM dedicated server: the process a server operator runs.
//!
//! # Owns
//! The server binary: argument and config parsing, wiring the server crates, running them.
//!
//! # Must not
//! Contain game-specific code (layering rule 5).
//! Hold logic worth a test; that lives in the core crates.
//!
//! # Depends on
//! `sixm-common` for config loading and logging setup, `sixm-telemetry` for
//! crash reporting. Planned: `sixm-net`, `sixm-sync`, `sixm-world`, `sixm-proto`
//! (apps -> core).
//!
//! # Entry points
//! `main`.

use std::path::PathBuf;
use std::process::ExitCode;

use sixm_common::{Config, Error, Role};

const USAGE: &str = "usage: sixm-server [--config <path>]";

fn main() -> ExitCode {
    sixm_telemetry::crash::panic_hook::install(Role::Server);
    let mut config_arg: Option<PathBuf> = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--help" || arg == "-h" {
            eprintln!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        if arg == "--config" {
            let Some(value) = args.next() else {
                eprintln!("error: --config needs a value");
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            };
            config_arg = Some(PathBuf::from(value));
            continue;
        }
        if let Some(value) = arg.to_str().and_then(|text| text.strip_prefix("--config=")) {
            if value.is_empty() {
                eprintln!("error: --config needs a value");
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
            config_arg = Some(PathBuf::from(value));
            continue;
        }
        eprintln!("error: unknown argument: {}", arg.to_string_lossy());
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }

    let default_path = Config::default_path(Role::Server);
    let path = config_arg.unwrap_or_else(|| default_path.clone());
    let config = match Config::load(&path) {
        Ok(config) => config,
        Err(Error::ConfigNotFound { path: missing }) => {
            eprintln!(
                "warning: config {} not found; using defaults (role default {})",
                missing.display(),
                default_path.display()
            );
            Config::default().with_env_overrides()
        }
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(1);
        }
    };

    let _guard = match sixm_common::logging::init(Role::Server, &config.log) {
        Ok(guard) => guard,
        Err(error) => {
            eprintln!("error: failed to initialise logging: {error}");
            return ExitCode::from(1);
        }
    };
    ExitCode::SUCCESS
}
