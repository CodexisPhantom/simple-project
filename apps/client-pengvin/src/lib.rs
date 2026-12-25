//! SixM client as a mod of PengVIn, the layer that runs the game natively on Linux.
//!
//! # Owns
//! The entry point that PengVIn calls, and the `mod.toml` beside the library.
//!
//! # Must not
//! Hold anything else: what the client does is the same for every layer, and what only PengVIn needs
//! is in `sixm-host`.
//!
//! # Depends on
//! `sixm-host` for all of it.
//!
//! # Entry points
//! `pengvin_mod_entry`, on the loader thread of PengVIn, before the game starts.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use sixm_host::pengvin::{self, HostApi, ModCallbacks};

/// The entry of the mod.
///
/// # Safety
/// `host` and `callbacks` are the tables of PengVIn.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pengvin_mod_entry(
    host: *const HostApi,
    callbacks: *mut ModCallbacks,
) -> bool {
    // SAFETY: the caller's, passed on.
    unsafe { pengvin::entry(host, callbacks) }
}
