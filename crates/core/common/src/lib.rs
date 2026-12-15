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
//! Nothing inside the workspace: this crate sits at the bottom of `crates/core/`. None yet.
//!
//! # Entry points
//! `Error` and `Result` (module `error`).
#![forbid(unsafe_code)]

pub mod error;

pub use error::{Error, Result};
