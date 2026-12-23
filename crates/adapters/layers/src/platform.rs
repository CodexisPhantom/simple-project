//! What the launcher needs of the operating system, one file per system with the same functions.

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub(crate) use unix::{
    delete_credential, is_locked, others_can_write, read_credential, register_links, replace,
    running, unregister_links, wait_for_end, write_credential,
};
#[cfg(windows)]
pub(crate) use windows::{
    delete_credential, is_locked, others_can_write, read_credential, register_links, replace,
    running, unregister_links, wait_for_end, write_credential,
};
