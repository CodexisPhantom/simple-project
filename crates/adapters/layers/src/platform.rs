//! What the launcher needs of the operating system, one file per system with the same functions.

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub(crate) use unix::{is_locked, others_can_write, replace, running};
#[cfg(windows)]
pub(crate) use windows::{is_locked, others_can_write, replace, running};
