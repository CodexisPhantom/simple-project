//! The adapter that implements `sixm-game-api` on GTA VI natives.
//!
//! # Owns
//! The native-table scanner, the invoker, the script thread, the async spawn tasks and the build
//! data loader.
//!
//! # Must not
//! Leak native ids, hashes, offsets or the 16-byte cell layout to another crate (layering rule 2).
//! Be depended on by a crate under `crates/core/` (layering rule 1).
//! Guess an unknown game build; it refuses to start and logs the reason (D12).
//!
//! # Depends on
//! Planned: `sixm-game-api`, `sixm-common`. None yet.
//!
//! # Entry points
//! None yet.
#![cfg(windows)]
