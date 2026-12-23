//! Linux, where the folders of a layer are in a Proton prefix, and macOS for development.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// Moves `staged` to `target` in one step. What was there is at `backup` afterwards.
pub(crate) fn replace(staged: &Path, target: &Path, backup: &Path) -> io::Result<()> {
    if target.exists() {
        fs::copy(target, backup)?;
    }
    fs::rename(staged, target)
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

/// Which process runs a layer. Proton starts it, and how to tell is for M10 to find out.
pub(crate) fn running(_exe_name: &str, _root: &Path) -> io::Result<Option<u32>> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Who opens the links of this user. A desktop file does it on Linux, which is for M10.
pub(crate) fn register_links(_scheme: &str, _command: &str) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

pub(crate) fn unregister_links(_scheme: &str, _command: &str) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
