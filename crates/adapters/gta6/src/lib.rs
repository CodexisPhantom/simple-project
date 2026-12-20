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
//! `sha2`, `thiserror` and `toml`. M1-002 adds image discovery support (`image`, `memory`),
//! build identity (`identity`), the minimum build-data loader (`build_data`) and the `.pdata`
//! native scan (`scan`).
//!
//! # Entry points
//! `image::Image`, `identity::BuildId`, `build_data::BuildData::parse`/`load_embedded` and
//! `scan::scan`.
#![cfg(windows)]

pub mod build_data;
pub mod error;
pub mod identity;
pub mod image;
pub mod memory;
pub mod scan;

#[cfg(test)]
mod test_support;

pub use build_data::BuildData;
pub use error::{Error, Result};
pub use identity::BuildId;
pub use image::Image;
pub use scan::{Bindings, ScanParams, scan};
