//! SixM client DLL: the module loaded into the game process.
//!
//! # Owns
//! The DLL entry point; it wires `sixm-host`, `sixm-gta6` and `sixm-client-core` together.
//!
//! # Must not
//! Hold logic worth a test: an app parses arguments and config, builds the crates' types and runs
//! them.
//! Know native ids, offsets or the loading rules of a layer; those stay in the adapters.
//!
//! # Depends on
//! Planned: `sixm-host`, `sixm-gta6`, `sixm-client-core`, following `apps -> adapters -> core`.
//! None yet.
//!
//! # Entry points
//! None yet; the exported DLL entry arrives with the first host issue.
#![cfg(windows)]
