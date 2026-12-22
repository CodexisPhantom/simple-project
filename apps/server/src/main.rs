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
//! crash reporting and the clock, `sixm-net` for the transport, the handshake and
//! the session registry, `sixm-proto` for the default port and `sixm-security` for the admission policy (apps -> core).
//!
//! # Entry points
//! `main`.

mod admission;
mod config;
mod listen;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use sixm_common::{Config, Error, Role};
use sixm_net::{NetConfig, SessionRegistry};
use sixm_telemetry::SystemClock;

use crate::config::ServerSections;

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

    let sections = match ServerSections::load(&path) {
        Ok(sections) => sections,
        Err(Error::ConfigNotFound { .. }) => ServerSections::default(),
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(1);
        }
    };

    // License file loading and verification arrive with M8-012/M8-004; until
    // then no verified certificate is available, so `auto` resolves to
    // developer mode.
    let certificate = None;
    let policy = match admission::build_policy(&sections.admission, &sections.net, certificate) {
        Ok(policy) => policy,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(1);
        }
    };
    admission::log_effective_capacity(&policy);

    let verifier = admission::build_verifier(&sections.admission);
    let settings = match sections.net.server_settings() {
        Ok(settings) => settings,
        Err(error) => {
            eprintln!("error: [net] game_build: {error}");
            return ExitCode::from(1);
        }
    };
    if sections.net.require_same_build && settings.build.is_none() {
        tracing::warn!("[net] game_build is not set: the game build of clients is not checked");
    }
    let mut net_config = NetConfig::from(&sections.net);
    if let Some(capacity) = policy.capacity() {
        net_config.capacity = usize::try_from(capacity).unwrap_or(usize::MAX);
    }
    let registry = Mutex::new(SessionRegistry::new(
        net_config.clone(),
        Box::new(verifier),
        Box::new(policy),
        Arc::new(SystemClock),
    ));

    match listen::run(net_config, sections.net.bind, registry, settings) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "server stopped");
            eprintln!("error: {error}");
            ExitCode::from(1)
        }
    }
}
