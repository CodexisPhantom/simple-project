//! Server world state.
//!
//! # Owns
//! The authoritative world: data-oriented state, structure of arrays plus generational ids (D15).
//!
//! # Must not
//! Depend on anything under `crates/adapters/` or `apps/` (layering rule 1).
//! Use an ECS framework (D15).
//! Use `unsafe`.
//!
//! # Depends on
//! Planned: `sixm-sync`, `sixm-proto`, `sixm-common`. None yet.
//!
//! # Entry points
//! None yet.
#![forbid(unsafe_code)]
