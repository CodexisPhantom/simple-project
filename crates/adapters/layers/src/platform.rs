//! What the launcher needs of the operating system, one file per system with the same functions.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub(crate) use linux::{
    delete_credential, end, read_credential, register_links, running, unregister_links,
    write_credential,
};
#[cfg(all(unix, not(target_os = "linux")))]
pub(crate) use unix::{
    delete_credential, read_credential, register_links, running, unregister_links, write_credential,
};
#[cfg(unix)]
pub(crate) use unix::{is_locked, others_can_write, replace, wait_for_end};
#[cfg(windows)]
pub(crate) use windows::{
    delete_credential, is_locked, others_can_write, read_credential, register_links, replace,
    running, unregister_links, wait_for_end, write_credential,
};

/// Ends the program that was started. Only a script of Linux leaves others behind.
#[cfg(not(target_os = "linux"))]
pub(crate) fn end(child: &mut std::process::Child) -> std::io::Result<()> {
    child.kill().and_then(|()| child.wait()).map(drop)
}
