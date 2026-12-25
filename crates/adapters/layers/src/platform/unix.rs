//! Linux, where the folders of a layer are in a Proton prefix, and macOS for development.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

/// Moves `staged` to `target` in one step. What was there is at `backup` afterwards, and who may do
/// what with it holds for the new file, as on Windows.
pub(crate) fn replace(staged: &Path, target: &Path, backup: &Path) -> io::Result<()> {
    if target.exists() {
        fs::set_permissions(staged, fs::metadata(target)?.permissions())?;
        fs::copy(target, backup)?;
    }
    fs::rename(staged, target)
}

/// What a store has under `name`: a user and a secret. Linux has its own, in `linux.rs`; macOS is
/// only for development and has none.
#[cfg(not(target_os = "linux"))]
pub(crate) fn read_credential(
    _name: &str,
) -> io::Result<Option<(String, zeroize::Zeroizing<String>)>> {
    Ok(None)
}

/// Puts a user and a secret into the store.
#[cfg(not(target_os = "linux"))]
pub(crate) fn write_credential(_name: &str, _user: &str, _secret: &str) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Takes them out of it.
#[cfg(not(target_os = "linux"))]
pub(crate) fn delete_credential(_name: &str) -> io::Result<()> {
    Ok(())
}

/// Whether trying again later may help.
pub(crate) fn is_locked(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::ResourceBusy
}

/// Whether everybody on this machine can write to `folder`.
pub(crate) fn others_can_write(folder: &Path) -> io::Result<bool> {
    const OTHERS_WRITE: u32 = 0o002;
    Ok(fs::metadata(folder)?.mode() & OTHERS_WRITE != 0)
}

/// Which process runs a layer: Linux has its own, in `linux.rs`.
#[cfg(not(target_os = "linux"))]
pub(crate) fn running(_exe_name: &str, _root: &Path) -> io::Result<Option<u32>> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Waits until a process of this user has ended, and returns whether it has.
pub(crate) fn wait_for_end(pid: u32, patience: Duration) -> io::Result<bool> {
    const LOOK: Duration = Duration::from_millis(50);
    for _ in 0..=patience.as_millis() / LOOK.as_millis() {
        // Signal 0 only asks. Whatever goes wrong otherwise, there is nothing to wait for.
        let mut ask = Command::new("kill");
        let ask = ask.args(["-0", &pid.to_string()]).stderr(Stdio::null());
        if !ask.status()?.success() {
            return Ok(true);
        }
        thread::sleep(LOOK);
    }
    Ok(false)
}

/// Who opens the links of this user: Linux has its own, in `linux/links.rs`.
#[cfg(not(target_os = "linux"))]
pub(crate) fn register_links(_scheme: &str, _program: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn unregister_links(_scheme: &str, _program: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
