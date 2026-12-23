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
//! `sha2`, `thiserror` and `toml`. It reads the mapped image (`image`, `memory`), knows its
//! identity (`identity`) and the data of its build (`build_data`), and finds its natives (`scan`,
//! `natives`).
//! Nothing in it needs Windows to compile, so its tests run everywhere.
//!
//! # Entry points
//! `image::Image`, `identity::BuildId`, `build_data::BuildData::load` and
//! `scan::scan`.

pub mod build_data;
pub mod config;
pub mod error;
pub mod identity;
pub mod image;
pub mod memory;
pub mod natives;
pub mod scan;

#[cfg(test)]
mod test_support;

pub use build_data::BuildData;
pub use config::Gta6Config;
pub use error::{Error, Result};
pub use identity::BuildId;
pub use image::Image;
pub use natives::{Handler, Native, Natives};
pub use scan::{Bindings, ScanParams, scan};
