//! Scripting host: the Lua state per resource, generated API glue and the script lifecycle.
//!
//! # Owns
//! The scripting host described in `docs/plan/scripting.md`: one Lua state per resource per side, the
//! sandbox, memory cap and CPU budget, the API glue generated from `wit/`, capability checks, the
//! scheduler, events, exports, commands, state bags, the profiler and diagnostics. So far: the WIT
//! layout, the convars a script may see, and one state with its sandbox, memory cap and CPU budget.
//!
//! # Must not
//! Depend on anything under `crates/adapters/` or `apps/` (layering rule 1).
//! Let a Lua type, name or resource handle leak into `wit/` (scripting.md §2.1).
//!
//! # Depends on
//! `mlua` for Luau, which stays behind this crate; `sixm-resources` for the convars and the names
//! of resources, `sixm-security` for capabilities, `sixm-common` for the log,
//! `sixm-telemetry` for the clock. Planned:
//! `sixm-game-api`.
//!
//! # Entry points
//! [`Vm`] (module `vm`), the state of one resource; [`TickBudget`] and [`TickReport`] (module
//! `budget`), what all of them use in a tick; [`Config`]; [`ScriptError`];
//! [`convar::ConvarView`]. The `wit_layout` integration test checks the package in `wit/`.
#![forbid(unsafe_code)]

pub mod budget;
pub mod config;
pub mod convar;
pub mod error;
mod sandbox;
pub mod vm;

pub use budget::{TickBudget, TickReport};
pub use config::Config;
pub use error::{Error, ErrorKind, Result, ScriptError};
pub use vm::{Outcome, Vm};
