//! Shared foundations: logging setup, config loading and the ids the other crates agree on.
//!
//! # Owns
//! The one `tracing` setup for every binary: the `SIXM_LOG` / config / role-default filter,
//! file and console layers, a bounded non-blocking ring (4096 lines by default) with a writer
//! thread behind it, daily log naming with retention and a per-file size safety net
//! (observability.md §2.3, §2.4). Lines dropped when the ring is full are counted, never
//! blocked on. Also re-exports the diagnostic path tree for binary authors and owns the
//! shared ids: [`EntityId`], [`ClientId`], [`SessionId`] and the wrapping [`Tick`] counter.
//!
//! # Must not
//! Let a binary build its own subscriber: call [`logging::init`] instead.
//! Grow into a grab bag: no `utils`, `helpers`, `manager` or `misc` module (rule 3).
//! Know the game, a layer or an adapter.
//! Use `unsafe`.
//!
//! # Depends on
//! `sixm-telemetry` (`Role`, paths and the error type). `sixm-telemetry` sits below this crate
//! (ADR-0025); nothing else in the workspace.
//!
//! # Entry points
//! `Error` and `Result` (module `error`), [`logging::init`], [`logging::sweep`],
//! [`LogSettings`], [`LoggingGuard`], [`logging::Throttle`], [`paths`], [`EntityId`],
//! [`ClientId`], [`SessionId`] and [`Tick`] (module `id`).
#![forbid(unsafe_code)]

pub mod config;
pub mod error;
pub mod id;
pub mod logging;
pub mod paths;

pub use config::{Config, ConfigError};
pub use error::{Error, Result};
pub use id::{ClientId, EntityId, SessionId, Tick};
pub use logging::{LogSettings, LoggingGuard};
pub use paths::Role;
