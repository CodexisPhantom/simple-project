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
//! `sixm-common` for config loading and logging setup, `sixm-telemetry` for roles.
//! Planned: `sixm-net`, `sixm-sync`, `sixm-world`, `sixm-proto` (apps -> core).
//!
//! # Entry points
//! `main`.

use sixm_common::{Config, ConfigError};
use sixm_telemetry::Role;

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut config_path: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if arg == "--help" || arg == "-h" {
            eprintln!("usage: sixm-server [--config <path>]");
            return std::process::ExitCode::SUCCESS;
        }
        if arg == "--config" {
            let Some(value) = args.get(index + 1) else {
                eprintln!("error: --config needs a value");
                eprintln!("usage: sixm-server [--config <path>]");
                return std::process::ExitCode::from(2);
            };
            config_path = Some(value.clone());
            index += 2;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--config=") {
            if value.is_empty() {
                eprintln!("error: --config needs a value");
                eprintln!("usage: sixm-server [--config <path>]");
                return std::process::ExitCode::from(2);
            }
            config_path = Some(value.to_string());
            index += 1;
            continue;
        }
        eprintln!("error: unknown argument: {arg}");
        eprintln!("usage: sixm-server [--config <path>]");
        return std::process::ExitCode::from(2);
    }

    let path = config_path
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| Config::default_path(Role::Server));
    let config = match Config::load(&path) {
        Ok(config) => config,
        Err(ConfigError::NotFound { path: missing }) => {
            eprintln!(
                "config {} not found; using documented defaults (role default {})",
                missing.display(),
                Config::default_path(Role::Server).display()
            );
            Config::default().with_env_overrides()
        }
        Err(error) => {
            eprintln!("{error}");
            return std::process::ExitCode::from(1);
        }
    };
    let _guard = sixm_common::logging::init(Role::Server, &config.log);
    std::process::ExitCode::SUCCESS
}
