//! SixM central services binary.
//!
//! # Owns
//! The `sixm-services` process entry point: argument parsing, config loading,
//! logging setup through `sixm-common`, building the router from
//! `sixm-central` and serving it (ADR-0024).
//!
//! # Must not
//! Hold logic worth a test; that lives in `sixm-central`.
//!
//! # Depends on
//! `sixm-central` for state and the router, `sixm-common` for config and
//! tracing, `sixm-telemetry` for the role and panic hook, `axum` and `tokio`
//! to serve.
//!
//! # Entry points
//! `main`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use sixm_central::{AppState, Config, Error, build_metrics_router, build_router, serve_tls};
use sixm_common::Config as CommonConfig;
use sixm_telemetry::Role;

const USAGE: &str = "usage: sixm-services [--config <path>]";

enum Args {
    Serve(Option<PathBuf>),
    Help,
}

fn parse_args() -> Result<Args, String> {
    let mut args = std::env::args_os().skip(1);
    let mut config_arg = None;
    while let Some(arg) = args.next() {
        if arg == "--help" || arg == "-h" {
            return Ok(Args::Help);
        }
        if arg == "--config" {
            let Some(value) = args.next() else {
                return Err("error: --config needs a value".to_owned());
            };
            config_arg = Some(PathBuf::from(value));
            continue;
        }
        if let Some(value) = arg.to_str().and_then(|text| text.strip_prefix("--config=")) {
            if value.is_empty() {
                return Err("error: --config needs a value".to_owned());
            }
            config_arg = Some(PathBuf::from(value));
            continue;
        }
        return Err(format!(
            "error: unknown argument: {}",
            arg.to_string_lossy()
        ));
    }
    Ok(Args::Serve(config_arg))
}

#[tokio::main]
async fn main() -> ExitCode {
    sixm_telemetry::crash::panic_hook::install(Role::Services);
    let config_arg = match parse_args() {
        Ok(Args::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(Args::Serve(path)) => path,
        Err(message) => {
            eprintln!("{message}");
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };

    let default_path = Config::default_path(Role::Services);
    let path = config_arg.unwrap_or_else(|| default_path.clone());
    let config = match Config::load(&path) {
        Ok(config) => config,
        Err(Error::ConfigNotFound { .. }) => {
            eprintln!(
                "warning: config {} not found; using defaults (role default {})",
                path.display(),
                default_path.display()
            );
            match Config::default().with_env_overrides() {
                Ok(config) => config,
                Err(error) => {
                    eprintln!("{error}");
                    return ExitCode::from(1);
                }
            }
        }
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(1);
        }
    };
    let common_config = match CommonConfig::load(&path) {
        Ok(config) => config,
        Err(sixm_common::Error::ConfigNotFound { .. }) => {
            CommonConfig::default().with_env_overrides()
        }
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(1);
        }
    };

    let _logging_guard = match sixm_common::logging::init(Role::Services, &common_config.log) {
        Ok(guard) => guard,
        Err(error) => {
            eprintln!("error: failed to initialise logging: {error}");
            return ExitCode::from(1);
        }
    };
    tracing::info!(
        event = "start",
        role = Role::Services.as_str(),
        "services starting"
    );

    let state = match AppState::connect(&config).await {
        Ok(state) => state,
        Err(error) => {
            tracing::error!(error = %error, "failed to start services");
            return ExitCode::from(1);
        }
    };
    let listener = match tokio::net::TcpListener::bind(config.bind).await {
        Ok(listener) => listener,
        Err(error) => {
            tracing::error!(bind = %config.bind, error = %error, "failed to bind HTTP listener");
            return ExitCode::from(1);
        }
    };
    if let Some(bind) = config.metrics_bind {
        let listener = match tokio::net::TcpListener::bind(bind).await {
            Ok(listener) => listener,
            Err(error) => {
                tracing::error!(%bind, %error, "failed to bind the listener for metrics");
                return ExitCode::from(1);
            }
        };
        let router = build_metrics_router(state.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
    }
    state.spawn_workers();
    if let Some(tls) = config.tls() {
        if let Err(error) = serve_tls(listener, tls, state, shutdown_signal()).await {
            tracing::error!(error = %error, "services server stopped with an error");
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }
    if !config.bind.ip().is_loopback() {
        tracing::warn!(
            event = "plain_http",
            bind = %config.bind,
            "no domain is configured, so passwords and tokens cross the network in the clear"
        );
    }
    let router = build_router(state).into_make_service_with_connect_info::<SocketAddr>();
    if let Err(error) = axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await
    {
        tracing::error!(error = %error, "services server stopped with an error");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}

/// Resolve on Ctrl-C, or on SIGTERM on Unix.
async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(error = %error, "failed to listen for Ctrl-C");
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut signal) => {
                let _ = signal.recv().await;
            }
            Err(error) => {
                tracing::error!(error = %error, "failed to listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
    tracing::info!(event = "shutdown", "shutdown signal received");
}
