//! CEF, the browser that draws the pages of resources (ui.md §1, §2 and §8, ADR-0010).
//!
//! # Owns
//! The check of the browser bundle in `%LOCALAPPDATA%\SixM\cef` and the file that asks the launcher
//! to repair it, what the game and the browser say to each other, and the game's side of it: a
//! `UiBackend` whose browser is another process.
//!
//! # Must not
//! Download anything (the launcher does, ADR-0011), load CEF into the game, create a window or a
//! graphics device (ADR-0019), put a CEF type in what `sixm-ui` sees, or believe what the browser's
//! process says.
//!
//! # Depends on
//! `sixm-ui` for the backend's trait, `sixm-layers` for file digests, `sixm-telemetry` for the clock.
//!
//! # Entry points
//! [`check_install`], [`oldest_version`] and [`Refusal`] (module [`install`]), [`CefBackend`],
//! [`Launch`], [`Connection`] and [`Files`] (module [`client`]), and the protocol (module [`wire`]).

pub mod client;
pub mod config;
pub mod error;
pub mod install;
pub mod wire;

pub use client::{CefBackend, Connection, Files, Launch};
pub use error::{Error, Result};
pub use install::{Refusal, check_install, oldest_version};
