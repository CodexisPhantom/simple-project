//! The adapter that enters the game process through a compatibility layer.
//!
//! # Owns
//! `DllMain` plumbing, the worker thread, host profiles per layer, image discovery, the detour
//! engine, the tick carrier and thread election, the present hook, the input hook, the vectored
//! exception handler and the client status file (layering rule 3).
//!
//! # Must not
//! Be depended on by a crate under `crates/core/` (layering rule 1).
//! Know GTA VI natives, ids or offsets; that is `sixm-gta6` (layering rule 2).
//!
//! # Depends on
//! `sixm-common` (logging setup), `sixm-telemetry` (paths and the crash-record formatter),
//! `sixm-layers` (layer data for the host profiles), `retour` for the `RawDetour` probe and
//! `windows-sys` for the Win32 calls.
//!
//! # Entry points
//! `attach::worker_thread` (spawned by `sixm-client`'s `DllMain`), `attach::fault_mode`,
//! `crash::arm_crash_handling`, `crash::loader_window::{enter, exit, is_inside}`,
//! `crash::raise_access_violation`, `detour::{install_probe, probe_calls, call_target}`,
//! # Depends on
//! `sixm-common` (logging setup), `sixm-telemetry` (paths and the crash-record formatter),
//! `sixm-layers` (layer data for the host profiles), `sixm-ui` (composite frame and frame-source
//! types for the present hook), `retour` for the `RawDetour` probe, `windows-sys` for the Win32
//! calls and `windows` for the D3D12/DXGI COM interfaces in the present hook.
//!
//! # Entry points
//! `attach::worker_thread` (spawned by `sixm-client`'s `DllMain`), `attach::fault_mode`,
//! `crash::arm_crash_handling`, `crash::loader_window::{enter, exit, is_inside}`,
//! `crash::raise_access_violation`, `detour::{install_probe, probe_calls, call_target}`,
//! `image::{discover, discover_default, select_candidate}`,
//! `input::{install, capture, release, captured, subscribe, producer}`,
//! `present::set_overlay_visible`, `profile::{HostProfile, detect, active}` and
//! `status::{ClientStatus, Phase, LoaderState}`. The spike modules are behind the default-on
//! `spike` cargo feature and are deleted at M1 exit (M1-013).
#![cfg(windows)]

#[cfg(feature = "spike")]
pub mod attach;
#[cfg(feature = "spike")]
pub mod config;
#[cfg(feature = "spike")]
pub mod crash;
#[cfg(feature = "spike")]
pub mod detour;
#[cfg(feature = "spike")]
pub mod error;
#[cfg(feature = "spike")]
mod ffi;
#[cfg(feature = "spike")]
pub mod image;
#[cfg(feature = "spike")]
pub mod input;
#[cfg(feature = "spike")]
pub mod metrics;
#[cfg(feature = "spike")]
pub mod present;
pub mod profile;
#[cfg(feature = "spike")]
pub mod status;

#[cfg(feature = "spike")]
pub use error::{Error, Result};
