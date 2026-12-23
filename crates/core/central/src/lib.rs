//! Central services for SixM: accounts, sessions, licenses and the master list.
//!
//! # Owns
//! The HTTP surface, PostgreSQL access, migrations and signing keys of the
//! `sixm-services` binary: the four bounded contexts (`account`, `session`,
//! `license`, `listing`), the one router that mounts them, configuration,
//! the connection pool and services signing keys (services.md §1, ADR-0024).
//!
//! # Must not
//! Know the game, a layer or an adapter. Hold launcher or client logic.
//!
//! # Depends on
//! `sixm-telemetry` for the clock abstraction and `sixm-security` for token,
//! ticket, certificate and key-list formats. The `license` and `listing`
//! handlers do not exist yet; M8-001 is the frame they fill in.
//!
//! # Entry points
//! [`AppState`] and [`build_router`] (module `app`), [`Config`] (module
//! `config`), [`Error`] and [`Result`] (module `error`), [`SigningKeys`] and
//! [`Signed`] (module `signing`), and internally `db` and the four context
//! router modules.
#![forbid(unsafe_code)]

mod account;
mod app;
mod config;
mod db;
mod error;
mod license;
mod listing;
mod session;
mod signing;

pub use app::{AppState, build_router};
pub use config::{ADMIN_TOKEN_BYTES, Config, SigningKeyEntry};
pub use error::{Error, Result};
pub use signing::{Signed, SigningKeys};
