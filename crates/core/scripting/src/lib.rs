//! Scripting host: the Lua state per resource, generated API glue and the script lifecycle.
//!
//! # Owns
//! The scripting host described in `docs/plan/scripting.md`: one Lua state per resource per side, the
//! sandbox, memory cap and CPU budget, the API glue generated from `wit/`, capability checks, the
//! scheduler, events, exports, commands, state bags, the profiler and diagnostics. So far: the WIT
//! layout, the convars a script may see, one state per resource with its sandbox, memory cap and CPU
//! budget, the generated functions of the host with their conversions and capability checks, the
//! threads and timeouts of all resources, their events, exports and commands, and the resources a
//! lifecycle starts here.
//!
//! # Must not
//! Depend on anything under `crates/adapters/` or `apps/` (layering rule 1).
//! Let a Lua type, name or resource handle leak into `wit/` (scripting.md §2.1).
//!
//! # Depends on
//! `mlua` for Luau, which stays behind this crate; `sixm-resources` for the manifests, the
//! packages, the convars and the lifecycle this host is the backend of, `sixm-security` for capabilities, `sixm-common` for the log,
//! `sixm-telemetry` for the clock, `sixm-proto` for the caps of a payload and the messages
//! events travel in. Planned:
//! `sixm-game-api`.
//!
//! The vendored Luau is 0.748, which `mlua` 0.12.3 brings as `luau0-src` 0.24.1. `Cargo.lock` holds
//! it, and an update for a hole in Luau is a change of that line and of this one, then a run of both
//! targets in `fuzz/` (security.md §8.1).
//!
//! # Entry points
//! [`LuaHost`] (module `host`), the resources of one side; [`ScriptBackend`], what a host for another
//! language has to do as well; [`api`], what the program around it
//! implements for them; [`Vm`] (module `vm`), the state of one resource; [`TickBudget`] and
//! [`TickReport`] (module `budget`), what all of them use in a tick; [`Config`]; [`ScriptError`];
//! [`convar::ConvarView`]. The `wit_layout` integration test checks the package in `wit/`.
#![forbid(unsafe_code)]

mod backend;
pub mod budget;
mod call;
mod calls;
mod command;
pub mod config;
pub mod convar;
mod convert;
mod diagnostics;
pub mod error;
mod events;
mod export;
#[rustfmt::skip]
mod generated;
mod handlers;
pub mod host;
mod kvp;
mod net;
mod page;
mod payload;
pub mod profiler;
mod resources;
mod running;
mod sandbox;
mod scheduler;
mod state_bag;
pub mod test;
mod typed;
pub mod vm;

pub use backend::ScriptBackend;
pub use budget::{TickBudget, TickReport};
pub use calls::Ticket;
pub use command::CommandInfo;
pub use config::Config;
pub use error::{Error, ErrorKind, Result, ScriptError};
pub use host::{LuaHost, Script};
pub use net::{Audience, Outgoing, Received, Violation};
pub use page::Page;
pub use profiler::ResourceProfile;
pub use resources::{Compiled, Order, syntax};
pub use vm::{Outcome, Vm};

/// The API of `wit/`: the traits a server or client implements, and their types.
pub mod api {
    pub use crate::call::{Caller, HostResult};
    pub use crate::convert::Bytes;
    pub use crate::generated::api::*;
    pub use crate::generated::types::*;
    pub use crate::generated::version::*;
}
