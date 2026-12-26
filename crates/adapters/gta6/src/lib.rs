//! The adapter that implements `sixm-game-api` on GTA VI natives.
//!
//! # Owns
//! The mapped image view, build identity, build data loading, the native-table scanner, and
//! later the invoker, script thread, async spawn tasks and game-api implementations.
//!
//! # Must not
//! Leak native ids, hashes, offsets or the 16-byte cell layout to another crate (layering rule 2).
//! Be depended on by a crate under `crates/core/` (layering rule 1).
//! Guess an unknown game build; it refuses to start and logs the reason (D12).
//!
//! # Depends on
//! `sixm-game-api`, `sixm-telemetry` (metrics and the clock), `sha2`, `thiserror`, `toml`, `tracing` and `windows-sys`. It reads the mapped image (`image`),
//! knows its identity (`identity`) and the data of its build (`build_data`), and finds its natives
//! (`scan`, `natives`), which `invoker` calls. `carrier` answers
//! what the tick of `sixm-host` asks. `world::Gta6Game` is the game for the core crates, with what
//! `player` and `camera` read, `spawn` creates and `entity` knows.
//! `memory` is the only reader of game memory, and `program` finds the running script with it. Only
//! `raw::Running` needs Windows, so the tests run everywhere.
//!
//! # Entry points
//! `image::Image`, `identity::BuildId`, `build_data::BuildData::load` and
//! `scan::scan`.

pub mod build_data;
pub mod camera;
pub mod carrier;
pub mod cell;
pub mod config;
mod entity;
pub mod error;
pub mod identity;
pub mod image;
pub mod invoker;
pub mod memory;
pub mod natives;
pub mod player;
pub mod program;
pub mod raw;
pub mod saves;
pub mod scan;
pub mod spawn;
pub mod world;

#[cfg(test)]
mod test_support;

pub use build_data::BuildData;
pub use carrier::Carrier;
pub use config::Gta6Config;
pub use error::{Error, Result};
pub use identity::BuildId;
pub use image::Image;
pub use invoker::Invoker;
pub use memory::Memory;
pub use natives::{Handler, Native, Natives};
pub use program::Program;
pub use scan::{Bindings, ScanParams, scan};
pub use spawn::{SpawnMetrics, SpawnRequest, Spawner};
pub use world::{Gta6Game, Host};
