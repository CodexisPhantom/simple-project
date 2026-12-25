//! Central services for SixM: accounts, sessions and the master list.
//!
//! # Owns
//! The HTTP surface, PostgreSQL access, migrations and signing keys of the
//! `sixm-services` binary: the four bounded contexts (`account`, `session`,
//! `listing`), the one router that mounts them, configuration,
//! the connection pool, services signing keys and the TLS of the listener with its certificates
//! (services.md §1, ADR-0024).
//!
//! # Must not
//! Know the game, a layer or an adapter. Hold launcher or client logic.
//!
//! # Depends on
//! `sixm-telemetry` for the clock abstraction and `sixm-security` for token,
//! ticket, certificate, listing-message and key-list formats.
//!
//! # Entry points
//! [`AppState`] and [`build_router`] (module `app`), [`Config`] (module
//! `config`), [`Error`] and [`Result`] (module `error`), [`SigningKeys`] and
//! [`Signed`] (module `signing`), [`serve_tls`] (module `tls`), and internally `db` and the four context
//! router modules.
#![forbid(unsafe_code)]

mod account;
mod admin;
mod app;
mod browser;
mod config;
mod db;
mod error;
mod listing;
mod mail;
mod metrics;
mod moderation;
mod rate_limit;
mod report;
mod retention;
mod session;
mod signing;
mod ticket;
mod tls;

pub use app::{AppState, build_router};
pub use config::{ADMIN_TOKEN_BYTES, Config, SigningKeyEntry};
pub use error::{Error, Result};
pub use mail::{Mail, MailError, Mailer};
pub use metrics::router as build_metrics_router;
pub use signing::{Signed, SigningKeys};
pub use tls::{Tls, serve_tls};
