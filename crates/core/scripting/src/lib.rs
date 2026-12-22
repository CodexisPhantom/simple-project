//! Scripting host: the Lua state per resource, generated API glue and the script lifecycle.
//!
//! # Owns
//! The scripting host described in `docs/plan/scripting.md`: one Lua state per resource per side, the
//! sandbox, memory cap and CPU budget, the API glue generated from `wit/`, capability checks, the
//! scheduler, events, exports, commands, state bags, the profiler and diagnostics. So far: the WIT
//! layout (M6-001) and the convars a script may see; the Lua host itself lands in M6-005 onward.
//!
//! # Must not
//! Depend on anything under `crates/adapters/` or `apps/` (layering rule 1).
//! Let a Lua type, name or resource handle leak into `wit/` (scripting.md §2.1).
//!
//! # Depends on
//! `sixm-resources` for the convars, `sixm-security` for capabilities. Planned: `sixm-game-api`,
//! `sixm-common`.
//!
//! # Entry points
//! [`convar::ConvarView`]. The `wit_layout` integration test checks the package in `wit/`.
#![forbid(unsafe_code)]

pub mod convar;
