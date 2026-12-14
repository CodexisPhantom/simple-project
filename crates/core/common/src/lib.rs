//! Shared foundations: logging setup, config loading and the ids the other crates agree on.
//!
//! # Owns
//! `tracing` setup, TOML config loading and shared ids. Nothing else (D16).
//!
//! # Must not
//! Grow into a grab bag: no `utils`, `helpers`, `manager` or `misc` module (rule 3).
//! Know the game, a layer or an adapter.
//! Use `unsafe`.
//!
//! # Depends on
//! `sixm-telemetry` for role-scoped paths (ADR-0025).
//!
//! # Entry points
//! [`Config`] and [`config::default_path`] for TOML config;
//! [`logging::init`] and [`LogSettings`] for logging setup.
#![forbid(unsafe_code)]

pub mod config;
pub mod logging;

pub use config::{Config, ConfigError};
pub use logging::{LogSettings, LoggingGuard};
