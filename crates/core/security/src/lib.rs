//! Security controls: limits, audit records and rate limiting.
//!
//! # Owns
//! The crate-wide defaults ([`Limits`]) that every later control reads, the
//! rate-limited audit emitter ([`AuditEmitter`]) and the token-bucket
//! [`RateLimiter`] used by event, control and join paths (security.md §5.1,
//! §7.2, implementation plan §1). This is the M3-010 skeleton: keys, tokens,
//! tickets, admission, event schemas and capabilities arrive in their own
//! issues.
//!
//! # Must not
//! Perform I/O, touch the game, or depend on an adapter or app (layering rule
//! 1). Restate a wire cap owned by `sixm-proto::limits`. Use `unsafe`.
//!
//! # Depends on
//! `sixm-common` for shared ids ([`sixm_common::SessionId`]), `sixm-proto` for
//! the wire caps ([`sixm_proto::limits`]) and `sixm-telemetry` for the injected
//! [`sixm_telemetry::Clock`].
//!
//! # Entry points
//! [`Error`] and [`Result`] (module `error`), [`Limits`] (module `config`),
//! [`AuditEmitter`], [`AuditKind`], [`AuditRecord`] and [`AuditSubject`]
//! (module `audit`), and [`BucketKey`], [`EventId`], [`RateLimiter`],
//! [`RatePolicy`] and [`ResourceId`] (module `rate`).
#![forbid(unsafe_code)]

pub mod audit;
pub mod config;
pub mod error;
pub mod rate;

pub use audit::{AuditEmitter, AuditKind, AuditRecord, AuditSubject};
pub use config::Limits;
pub use error::{Error, Result};
pub use rate::{BucketKey, EventId, RateLimiter, RatePolicy, ResourceId};
