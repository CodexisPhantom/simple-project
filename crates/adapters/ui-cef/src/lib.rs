//! CEF, the browser that draws the pages of resources (ui.md §1, §2 and §8, ADR-0010).
//!
//! # Owns
//! The check of the browser bundle in `%LOCALAPPDATA%\SixM\cef` and the file that asks the launcher
//! to repair it, what the game and the browser say to each other, both sides of it (a `UiBackend` for
//! the game, and CEF's browser process for `sixm-ui-helper`), and the rules for what a page may load.
//!
//! # Must not
//! Download anything (the launcher does, ADR-0011), load CEF into the game, create a window or a
//! graphics device (ADR-0019), put a CEF type in what `sixm-ui` sees, or believe what the browser's
//! process says.
//!
//! # Depends on
//! `sixm-ui` for the backend's trait, `sixm-layers` for file digests, `sixm-telemetry` for the clock, on
//! Windows and Linux the types of CEF's C API (`cef-dll-sys`, which downloads and links nothing), and on
//! Windows D3D11 for the textures that the helper shares (module `paint`).
//!
//! # Entry points
//! [`check_install`], [`report_mismatch`], [`oldest_version`] and [`Refusal`] (module [`install`]),
//! [`CefBackend`],
//! [`Launch`], [`Connection`] and [`Files`] (module [`client`]), the protocol (module [`wire`]) and what
//! a URL gets (module [`serve`]). On Windows and Linux `launch::BundleLauncher` starts the helper, and
//! `helper::run` is the helper's program. Linux has no shared textures: there the pictures go through
//! memory (module [`picture`]).

pub mod client;
pub mod config;
pub mod error;
#[cfg(any(windows, target_os = "linux"))]
pub mod helper;
pub mod input;
pub mod install;
#[cfg(windows)]
pub mod launch;
#[cfg(target_os = "linux")]
#[path = "launch_linux.rs"]
pub mod launch;
#[cfg(windows)]
pub mod paint;
pub mod picture;
pub mod sandbox;
pub mod serve;
pub mod wire;

pub use client::{CefBackend, Connection, Files, GameAdapter, HelperProcess, Launch, SharedHandle};
pub use error::{Error, Result};
pub use install::{Refusal, check_install, oldest_version, report_mismatch};
