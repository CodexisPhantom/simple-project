//! Files that only their owner may read, and that are there whole or not at all (services.md §5).

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

/// Writes `text` to `path`. The old file stays until the new one is complete.
pub(crate) fn save(path: &Path, text: &str) -> io::Result<()> {
    let mut new = path.as_os_str().to_owned();
    new.push(".new");
    let new = Path::new(&new);
    // One that an interrupted save left.
    match fs::remove_file(new) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let written = write_new(new, text).and_then(|()| fs::rename(new, path));
    if written.is_err() {
        let _ = fs::remove_file(new);
    }
    written
}

fn write_new(path: &Path, text: &str) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    #[cfg(windows)]
    owner_only(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

/// Leaves one entry in the access list of the file: all rights for its owner.
///
/// The Windows call for this needs `unsafe`, which a core crate does not have; `icacls` is a part
/// of Windows. `S-1-3-4` is the number of "owner rights": names depend on the language.
#[cfg(windows)]
fn owner_only(path: &Path) -> io::Result<()> {
    let system = std::env::var_os("SystemRoot")
        .ok_or_else(|| io::Error::other("SystemRoot is not set, so icacls cannot be found"))?;
    let icacls = Path::new(&system).join("System32").join("icacls.exe");
    // In a folder that hands nothing down, Windows writes its usual entries into the file itself.
    // The second call takes only inherited ones away, so the first one clears those.
    for change in [
        &["/reset"][..],
        &["/inheritance:r", "/grant:r", "*S-1-3-4:F"],
    ] {
        let done = std::process::Command::new(&icacls)
            .arg(path)
            .args(change)
            .output()?;
        if !done.status.success() {
            return Err(io::Error::other("icacls could not make the file private"));
        }
    }
    Ok(())
}
