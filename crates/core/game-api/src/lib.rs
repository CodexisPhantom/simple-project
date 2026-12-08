//! The game-facing traits, in game terms.
//!
//! # Owns
//! The traits `Game`, `World`, `Entity`, `Ped`, `Vehicle`, `Player`, `Camera`, `Input`, `Tick` and
//! `Frame`: the only game vocabulary a core crate may use.
//!
//! # Must not
//! Contain native ids, addresses, offsets or third-party types (layering rule 2).
//! Know an adapter.
//! Use `unsafe`.
//!
//! # Depends on
//! Planned: `sixm-common`. None yet.
//!
//! # Entry points
//! None yet.
#![forbid(unsafe_code)]
