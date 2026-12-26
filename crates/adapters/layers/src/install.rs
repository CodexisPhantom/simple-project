//! Puts the client DLL into the mods folder of a layer, and takes it out again (launcher.md §5).
//!
//! The new file is written beside its place under a name that no loader picks up, checked, and moved
//! over the old one in one step. At every moment the folder has a whole DLL or none, and the one
//! before stays as the backup. Whether the game is closed is for the caller to find out first.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use semver::Version;

use crate::digest::FileDigest;
use crate::error::{Error, Result};
use crate::locate::ModsFolders;
use crate::pe;
use crate::platform;
use crate::shadow::{CLIENT_DLL, PRODUCT, is_ours};

/// How often a locked file is tried again. A virus scanner lets go soon, a game does not.
const RETRIES: u32 = 3;
const RETRY_AFTER: Duration = Duration::from_millis(250);

/// A client DLL that was downloaded, and what the manifest says it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Download {
    /// Where it is.
    pub path: PathBuf,
    /// Its version.
    pub version: Version,
    /// What it has to be. It is checked again here: the file may have changed since.
    pub sha256: FileDigest,
}

/// An installed client DLL. The launcher keeps the digest: it proves later that the file is ours.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    /// Where it is.
    pub path: PathBuf,
    /// Its version.
    pub version: Version,
    /// Its digest.
    pub sha256: FileDigest,
}

/// The files of an install, all in the same folder so that a move between them is one step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallPlan {
    /// The DLL that the layer loads.
    pub target: PathBuf,
    /// The new one, until it is whole.
    pub staged: PathBuf,
    /// The one before.
    pub backup: PathBuf,
}

impl InstallPlan {
    /// The files in the install folder of a layer.
    pub fn new(folders: &ModsFolders) -> Self {
        let file = |ending| folders.install.join(format!("{CLIENT_DLL}{ending}"));
        Self {
            target: file(""),
            staged: file(".part"),
            backup: file(".old"),
        }
    }

    fn folder(&self) -> &Path {
        self.target.parent().unwrap_or(Path::new(""))
    }
}

/// What [`uninstall`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Removed {
    /// The files that are gone.
    pub removed: Vec<PathBuf>,
    /// Files with our name that are not provably ours. They are still there.
    pub skipped: Vec<PathBuf>,
}

/// The client in the folder of `launcher`, as in a build of a developer or a folder for a test. It is
/// trusted as much as the launcher beside it.
pub fn beside(launcher: &Path) -> Option<Download> {
    // As cargo names it first: a renamed copy of it may be from an older build.
    ["sixm_client.dll", CLIENT_DLL].iter().find_map(|name| {
        let path = launcher.with_file_name(name);
        let product = pe::product(&path).ok()??;
        let version = product.version.filter(|_| product.name == PRODUCT)?;
        let sha256 = FileDigest::of_file(&path).ok()?;
        Some(Download {
            path,
            version,
            sha256,
        })
    })
}

/// Installs `download`. When it fails the DLL that was there is still there.
pub fn install(plan: &InstallPlan, download: &Download) -> Result<Installed> {
    prepare(plan.folder())?;
    swap(plan, download)
}

/// The same for a file in a folder that is what it is: the one the user put the launcher into.
pub fn swap(plan: &InstallPlan, download: &Download) -> Result<Installed> {
    let had_target = plan.target.exists();
    let staged = stage(plan, download).and_then(|()| {
        let replace = || platform::replace(&plan.staged, &plan.target, &plan.backup);
        with_retries(replace).map_err(|source| failed(&plan.target, source))
    });
    if let Err(error) = staged {
        // Neither can fail in a way that says more than the error at hand.
        let _ = fs::remove_file(&plan.staged);
        if had_target && !plan.target.exists() {
            let _ = fs::rename(&plan.backup, &plan.target);
        }
        return Err(error);
    }
    if let Err(error) = check(&plan.target, download.sha256) {
        if had_target {
            revert(plan)?;
        } else {
            fs::remove_file(&plan.target).map_err(|source| failed(&plan.target, source))?;
        }
        return Err(error);
    }
    Ok(Installed {
        path: plan.target.clone(),
        version: download.version.clone(),
        sha256: download.sha256,
    })
}

/// Puts the DLL from before the last install back.
pub fn revert(plan: &InstallPlan) -> Result<()> {
    with_retries(|| fs::rename(&plan.backup, &plan.target))
        .map_err(|source| failed(&plan.backup, source))
}

/// Removes the client from the folder it was installed into. `installed` are the digests of what the
/// launcher installed; without one of them a file has to say that it is of SixM.
pub fn uninstall(plan: &InstallPlan, installed: &[FileDigest]) -> Result<Removed> {
    let folder = plan.folder();
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Removed::default()),
        Err(error) => return Err(failed(folder, error)),
    };
    let names = [&plan.target, &plan.staged, &plan.backup].map(|it| it.file_name());
    let mut result = Removed::default();
    for entry in entries {
        let path = entry.map_err(|source| failed(folder, source))?.path();
        let is_named = |name| {
            path.file_name()
                .is_some_and(|it| it.eq_ignore_ascii_case(name))
        };
        if !names.into_iter().flatten().any(is_named) || !path.is_file() {
            continue;
        }
        if is_ours(&path, installed) {
            with_retries(|| fs::remove_file(&path)).map_err(|source| failed(&path, source))?;
            result.removed.push(path);
        } else {
            result.skipped.push(path);
        }
    }
    result.removed.sort();
    result.skipped.sort();
    Ok(result)
}

/// Makes the folder, with those above it: a layer that keeps its data elsewhere may read mods from a
/// folder that nobody has made yet. Refuses one that others can write to: whatever is in
/// there runs with the rights of this user.
pub(crate) fn prepare(folder: &Path) -> Result<()> {
    fs::create_dir_all(folder).map_err(|source| failed(folder, source))?;
    match platform::others_can_write(folder) {
        Ok(false) => Ok(()),
        Ok(true) => Err(Error::SharedFolder(folder.to_owned())),
        Err(source) => Err(failed(folder, source)),
    }
}

/// Writes the new file, and reads it back from the same handle.
pub(crate) fn stage(plan: &InstallPlan, download: &Download) -> Result<()> {
    let staged = |source| failed(&plan.staged, source);
    let mut from = File::open(&download.path).map_err(|source| failed(&download.path, source))?;
    // An install that was interrupted leaves one. Of a link, this removes the link.
    match fs::remove_file(&plan.staged) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(staged(error)),
        _ => {}
    }
    // Fails when anything is there by now, also a link.
    let mut options = OpenOptions::new();
    let mut to = options
        .read(true)
        .write(true)
        .create_new(true)
        .open(&plan.staged)
        .map_err(staged)?;
    io::copy(&mut from, &mut to).map_err(staged)?;
    to.sync_all().map_err(staged)?;
    to.rewind().map_err(staged)?;
    let found = FileDigest::of_reader(&mut to).map_err(staged)?;
    expect(&download.path, download.sha256, found)
}

fn check(path: &Path, expected: FileDigest) -> Result<()> {
    let found = FileDigest::of_file(path).map_err(|source| failed(path, source))?;
    expect(path, expected, found)
}

pub(crate) fn expect(path: &Path, expected: FileDigest, found: FileDigest) -> Result<()> {
    if found == expected {
        return Ok(());
    }
    Err(Error::DigestMismatch {
        path: path.to_owned(),
        expected,
        found,
    })
}

pub(crate) fn failed(path: &Path, source: io::Error) -> Error {
    Error::File {
        path: path.to_owned(),
        source,
    }
}

pub(crate) fn with_retries<T>(mut act: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 0..RETRIES {
        match act() {
            Err(error) if platform::is_locked(&error) => thread::sleep(RETRY_AFTER),
            result => return result,
        }
    }
    act()
}
