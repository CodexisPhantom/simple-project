//! Linux, where the folders of a layer are in a Proton prefix, and macOS for development.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Moves `staged` to `target` in one step. What was there is at `backup` afterwards, and who may do
/// what with it holds for the new file, as on Windows.
pub(crate) fn replace(staged: &Path, target: &Path, backup: &Path) -> io::Result<()> {
    if target.exists() {
        fs::set_permissions(staged, fs::metadata(target)?.permissions())?;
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

/// Waits until a process of this user has ended, and returns whether it has.
pub(crate) fn wait_for_end(pid: u32, patience: Duration) -> io::Result<bool> {
    const LOOK: Duration = Duration::from_millis(50);
    let started = Instant::now();
    loop {
        // Signal 0 only asks. Whatever goes wrong otherwise, there is nothing to wait for.
        let mut ask = Command::new("kill");
        let ask = ask.args(["-0", &pid.to_string()]).stderr(Stdio::null());
        if !ask.status()?.success() {
            return Ok(true);
        }
        if started.elapsed() >= patience {
            return Ok(false);
        }
        thread::sleep(LOOK);
    }
}

/// Who opens the links of this user. A desktop file does it on Linux, which is for M10.
pub(crate) fn register_links(_scheme: &str, _command: &str) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

pub(crate) fn unregister_links(_scheme: &str, _command: &str) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
