//! CEF, the browser that draws the pages of resources (ui.md §2 and §8, ADR-0010).
//!
//! # Owns
//! The check of the browser bundle in `%LOCALAPPDATA%\SixM\cef` and the file that asks the launcher
//! to repair it.
//!
//! # Must not
//! Download anything (the launcher does, ADR-0011), load CEF into the game, create a window or a
//! graphics device (ADR-0019), or put a CEF type in what `sixm-ui` sees.
//!
//! # Depends on
//! `sixm-ui` for the backend's types, `sixm-layers` for file digests.
//!
//! # Entry points
//! [`check_install`], [`oldest_version`] and [`Refusal`] (module [`install`]).

pub mod error;
pub mod install;

pub use error::{Error, Result};
pub use install::{Refusal, check_install, oldest_version};
