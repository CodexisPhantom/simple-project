//! The browser bundle for the pages of resources, below `%LOCALAPPDATA%\SixM\cef` (launcher.md §8).
//!
//! Every version has a folder of its own, because a game that runs has the files of the old one open.
//! A bundle is unpacked beside its place and moved there in one step. The last file in it is
//! `version.txt`:
//!
//! ```text
//! cef-version 133.0.0-sixm.1
//! sha256:0f1e2d… libcef.dll
//! sha256:5f4e3d… locales/en-US.pak
//! sixm-build 0.1.0
//! ```
//!
//! It says that the bundle is whole, not that it is ours: that is what the manifest is for.

use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};

use lzma_rust2::XzReader;
use semver::Version;
use serde::Deserialize;
use zip::{CompressionMethod, ZipArchive};

use crate::digest::FileDigest;
use crate::error::{Error, Result};
use crate::install::{expect, failed, prepare, with_retries};
use crate::manifest::{Artifact, is_file_name};

const RECEIPT: &str = "version.txt";
const STATUS: &str = "cef-status.toml";
/// How many times its own size an archive may unpack to. The libraries and tables of a browser get to
/// about three.
const MOST_GROWTH: u64 = 10;
/// The most that unpacking an xz entry may take, in KiB. The size of its dictionary is written in the
/// file: `xz -9` takes 64 MiB.
const XZ_MEMORY_KIB: u32 = 128 * 1024;

/// What the client found wrong with the bundle (ui.md §8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CefState {
    /// There is none.
    Missing,
    /// It has another version.
    Mismatch,
    /// A file in it changed.
    Corrupt,
}

/// The file `cef-status.toml`, which the client writes when it cannot use the bundle.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct CefStatus {
    /// What is wrong.
    pub state: CefState,
    /// The version that the client needs.
    #[serde(default)]
    pub expected: String,
    /// The version that is there.
    #[serde(default)]
    pub found: String,
    /// The file that changed.
    #[serde(default)]
    pub bad_file: Option<String>,
}

impl CefStatus {
    /// Reads it from the folder of SixM. A file that makes no sense is the same as none.
    pub fn read(data: &Path) -> Option<Self> {
        toml::from_str(&fs::read_to_string(data.join(STATUS)).ok()?).ok()
    }

    /// Forgets it, once there is a new bundle. The client looks for itself again.
    pub fn clear(data: &Path) -> Result<()> {
        let path = data.join(STATUS);
        match fs::remove_file(&path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(failed(&path, error)),
            _ => Ok(()),
        }
    }
}

/// Unpacks `archive`, which has to be `artifact`, into its folder below `root`. `build` is the version
/// of SixM that does it. When it fails the bundles that were there are still there.
pub fn install(
    archive: &Path,
    artifact: &Artifact,
    build: &Version,
    root: &Path,
) -> Result<PathBuf> {
    let read = |source| failed(archive, source);
    // One handle from the check to the last byte: nobody can put another file in between.
    let mut file = File::open(archive).map_err(read)?;
    let found = FileDigest::of_reader(&mut file).map_err(read)?;
    expect(archive, artifact.sha256, found)?;
    file.rewind().map_err(read)?;
    let mut zip = ZipArchive::new(file).map_err(|error| broken(archive, error))?;
    let files = inspect(&mut zip, archive, artifact.size)?;

    fs::create_dir_all(root).map_err(|source| failed(root, source))?;
    prepare(root)?;
    let name = artifact.version.to_string();
    let target = root.join(&name);
    let staged = root.join(format!("{name}.part"));
    clear(&staged)?;
    let placed = unpack(&mut zip, &files, archive, &staged).and_then(|lines| {
        let receipt = format!("cef-version {name}\n{lines}sixm-build {build}\n");
        write_new(&staged.join(RECEIPT), &mut receipt.as_bytes())?;
        place(&staged, &target, &root.join(format!("{name}.old")))
    });
    if let Err(error) = placed {
        // The error at hand says more than one about the rest.
        let _ = fs::remove_dir_all(&staged);
        return Err(error);
    }
    tracing::info!(folder = %target.display(), files = files.len(), "browser bundle installed");
    Ok(target)
}

/// Whether the bundle is there with all its files. What is in them is for the client to check.
pub fn is_whole(root: &Path, version: &Version) -> bool {
    let folder = root.join(version.to_string());
    let Ok(receipt) = fs::read_to_string(folder.join(RECEIPT)) else {
        return false;
    };
    let mut lines = receipt.lines();
    let is_named = lines.next() == Some(&format!("cef-version {version}"));
    let is_finished = lines
        .next_back()
        .is_some_and(|it| it.starts_with("sixm-build "));
    let is_there = |line: &str| {
        let file = line.split_once(' ').map(|(_, file)| file);
        file.is_some_and(|it| folder.join(it).is_file())
    };
    is_named && is_finished && lines.all(is_there)
}

/// Removes the bundles except `keep`, and except one that a game still has open.
pub fn remove_others(root: &Path, keep: Option<&Version>) {
    let keep = keep.map(Version::to_string).unwrap_or_default();
    let folders = fs::read_dir(root).into_iter().flatten().flatten();
    for folder in folders.filter(|it| *it.file_name() != *keep) {
        let path = folder.path();
        // Windows moves no folder with an open file in it, so this is all or nothing.
        let trash = root.join(format!("{}.trash", folder.file_name().display()));
        if fs::rename(&path, &trash).is_err() || fs::remove_dir_all(&trash).is_err() {
            tracing::info!(folder = %path.display(), "an old browser bundle stays");
        }
    }
}

/// The files of the archive by number, if every one may be written and they are not too much.
fn inspect(zip: &mut ZipArchive<File>, archive: &Path, size: u64) -> Result<Vec<(usize, String)>> {
    let mut files = Vec::new();
    let mut total = 0_u64;
    for at in 0..zip.len() {
        let entry = zip.by_index(at).map_err(|error| broken(archive, error))?;
        let name = entry.name().map_err(|error| broken(archive, error))?;
        let name = name.into_owned();
        let refused = |why| {
            Err(Error::ArchiveEntry {
                entry: name.clone(),
                why,
            })
        };
        let is_dir = entry.is_dir();
        let path = if is_dir {
            name.trim_end_matches('/')
        } else {
            &name
        };
        // Also for a folder, although only files are written.
        if !path.split('/').all(is_file_name) {
            return refused("which is not a path below its folder");
        }
        if entry.is_symlink() {
            return refused("which is a link");
        }
        if path.eq_ignore_ascii_case(RECEIPT) {
            return refused("which only the launcher writes");
        }
        total = total.saturating_add(entry.size());
        if total > size.saturating_mul(MOST_GROWTH) {
            return refused("and with it unpacks to far more than its size");
        }
        if !is_dir {
            files.push((at, name));
        }
    }
    Ok(files)
}

/// Writes the files, and returns their lines of the receipt.
fn unpack(
    zip: &mut ZipArchive<File>,
    files: &[(usize, String)],
    archive: &Path,
    folder: &Path,
) -> Result<String> {
    let mut lines = String::new();
    for (at, name) in files {
        let path = folder.join(name);
        let parent = path.parent().unwrap_or(folder);
        fs::create_dir_all(parent).map_err(|source| failed(parent, source))?;
        let damaged = |error| broken(archive, error);
        let (size, method, is_program) = {
            let entry = zip.by_index_raw(*at).map_err(damaged)?;
            let is_program = entry.unix_mode().is_some_and(|mode| mode & 0o111 != 0);
            (entry.size(), entry.compression(), is_program)
        };
        // An xz stream checks itself, and only here does its decoder get a limit.
        let mut from: Box<dyn Read + '_> = if method == CompressionMethod::XZ {
            let packed = zip.by_index_raw(*at).map_err(damaged)?;
            Box::new(XzReader::new_mem_limit(packed, false, XZ_MEMORY_KIB))
        } else {
            Box::new(zip.by_index(*at).map_err(damaged)?)
        };
        // The size was counted, so the entry may not grow past it.
        let digest = write_new(&path, &mut (&mut from).take(size))?;
        // The checksum at the end is looked at only when a read gets there.
        if from.read(&mut [0]).map_err(|error| damaged(error.into()))? != 0 {
            return Err(Error::ArchiveEntry {
                entry: name.clone(),
                why: "which is longer than it says",
            });
        }
        if is_program {
            make_runnable(&path)?;
        }
        let _ = writeln!(lines, "sha256:{digest} {name}");
    }
    Ok(lines)
}

/// Lets the system run the file: the bundle of Linux has a program.
#[cfg(unix)]
fn make_runnable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
        .map_err(|source| failed(path, source))
}

#[cfg(not(unix))]
fn make_runnable(_: &Path) -> Result<()> {
    Ok(())
}

/// Writes a file that is not there yet, and returns the digest of what is in it.
fn write_new(path: &Path, from: &mut impl Read) -> Result<FileDigest> {
    let written = |source| failed(path, source);
    let mut options = OpenOptions::new();
    let mut file = options
        .read(true)
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(written)?;
    io::copy(from, &mut file).map_err(written)?;
    file.sync_all().map_err(written)?;
    file.rewind().map_err(written)?;
    FileDigest::of_reader(&mut file).map_err(written)
}

/// Moves the new folder to its place. One of the same version is broken, or it would not be replaced.
fn place(staged: &Path, target: &Path, old: &Path) -> Result<()> {
    let is_there = target.exists();
    if is_there {
        clear(old)?;
        with_retries(|| fs::rename(target, old)).map_err(|source| failed(target, source))?;
    }
    if let Err(source) = with_retries(|| fs::rename(staged, target)) {
        if is_there {
            fs::rename(old, target).map_err(|source| failed(target, source))?;
        }
        return Err(failed(target, source));
    }
    if is_there && let Err(error) = clear(old) {
        tracing::warn!(%error, "the broken browser bundle stays");
    }
    Ok(())
}

fn clear(folder: &Path) -> Result<()> {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(failed(folder, error)),
        _ => Ok(()),
    }
}

fn broken(archive: &Path, error: zip::result::ZipError) -> Error {
    Error::Archive {
        path: archive.to_owned(),
        source: error.into(),
    }
}
