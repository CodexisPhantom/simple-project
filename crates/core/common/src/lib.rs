//! Shared foundations: logging setup, paths and the ids the other crates agree on.
//!
//! # Owns
//! Logging setup + paths for binaries (modules `logging`, `paths`).
//!
//! # Must not
//! Build subscribers in binaries (call [`logging::init`] instead).
//! Use `unsafe`.
//! Know the game, a layer or an adapter.
//!
//! # Depends on
//! `sixm-telemetry` only.
//!
//! # Entry points
//! [`logging::init`], [`LogSettings`], [`LoggingGuard`], [`logging::Throttle`], [`paths`].
#![forbid(unsafe_code)]

pub mod logging;
pub mod paths;

pub use logging::{LogSettings, LoggingGuard};
pub use paths::Role;
