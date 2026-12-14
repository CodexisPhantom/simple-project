//! Scripting API: the WIT package under `wit/api` and everything generated from it.
//!
//! # Owns
//! The `sixm:api` WIT package (one interface per domain, two worlds) and the
//! generated glue, stubs and docs built from it by `cargo xtask codegen`.
//!
//! # Must not
//! Hand-write what codegen owns: no hand-rolled glue for a WIT function.
//!
//! # Depends on
//! `wit/api`, `wit/lua-names.toml`, `wit/capabilities.toml` as codegen inputs.
//!
//! # Entry points
//! None yet: the interfaces land here first (M6-001), the generator in M6-002.
#![forbid(unsafe_code)]
