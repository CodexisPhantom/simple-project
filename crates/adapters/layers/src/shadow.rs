//! Copies of the client in the mods folders of a layer, and which of them runs (launcher.md §6).
//!
//! The loader goes through its folders in order, in each one by file name, and skips a name it has
//! seen in an earlier folder. A copy that somebody left in an earlier folder so runs instead of the
//! one that the launcher installed, whatever its version.
//!
//! The answer holds for the moment of the scan: whoever starts the layer scans again right before.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use semver::Version;

use crate::digest::FileDigest;
use crate::error::{Error, Result};
use crate::layer::ClientFiles;
use crate::locate::ModsFolders;
use crate::pe::{self, Product};

/// The file name of the client in a mods folder.
pub const CLIENT_DLL: &str = "sixm-client.dll";
/// What the version resource of the client calls its product.
pub const PRODUCT: &str = "SixM";

/// A copy of the client in a mods folder, or a file that has its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shadowing {
    /// Where it is.
    pub path: PathBuf,
    /// Its version, if the file says so.
    pub version: Option<Version>,
    /// Whether this is the one that runs.
    pub wins: bool,
    /// Whether it is provably a file of SixM. Nothing else may be removed.
    pub is_ours: bool,
}

/// Looks through the folders of a layer, in the order of its loader. The copy that belongs there is
/// in the list too. `installed` are the digests of what the launcher installed.
///
/// A folder that does not exist holds nothing. One that cannot be read may hide a copy, so it is an
/// error.
pub fn scan(folders: &ModsFolders, installed: &[FileDigest]) -> Result<Vec<Shadowing>> {
    if folders.client == ClientFiles::Pengvin {
        return Ok(package(folders));
    }
    let mut copies = Vec::new();
    let mut names = HashSet::new();
    let mut visited = HashSet::new();
    for folder in &folders.folders {
        // Two folders of a profile are the same when the executable is in the root.
        if !visited.insert(folder) {
            continue;
        }
        for path in mods_in(folder)? {
            let name = lowercase_name(&path);
            let product = pe::product(&path).ok().flatten();
            let is_first = names.insert(name.clone());
            let Some((version, is_ours)) = identify(&path, &name, product, installed) else {
                continue;
            };
            let wins = is_first && copies.iter().all(|it: &Shadowing| !it.wins);
            copies.push(Shadowing {
                path,
                version,
                wins,
                is_ours,
            });
        }
    }
    Ok(copies)
}

/// The copy that runs instead of the installed one. The game must not start before it is gone; the
/// other copies are only worth a warning.
pub fn blocking<'a>(copies: &'a [Shadowing], folders: &ModsFolders) -> Option<&'a Shadowing> {
    let is_installed = |copy: &Shadowing| {
        copy.path.parent() == Some(&folders.install)
            && lowercase_name(&copy.path) == folders.client.library()
    };
    copies.iter().find(|it| it.wins && !is_installed(it))
}

/// The client in PengVIn's mods folder. A package has a folder of its own, so no other copy can
/// stand before it, and `mod.toml` says its version.
fn package(folders: &ModsFolders) -> Vec<Shadowing> {
    let path = folders.library();
    if !path.is_file() {
        return Vec::new();
    }
    let manifest = fs::read_to_string(folders.install.join("mod.toml")).ok();
    let table = manifest.and_then(|it| it.parse::<toml::Table>().ok());
    let version = table.and_then(|it| it.get("version")?.as_str()?.parse().ok());
    vec![Shadowing {
        path,
        version,
        wins: true,
        is_ours: true,
    }]
}

/// The version of a copy of the client, and whether it is certain to be one. `None` for the mods of
/// others.
fn identify(
    path: &Path,
    name: &str,
    product: Option<Product>,
    installed: &[FileDigest],
) -> Option<(Option<Version>, bool)> {
    let product = product.filter(|it| it.name == PRODUCT);
    if product.is_none() && name != CLIENT_DLL {
        return None;
    }
    let is_ours = product.is_some() || is_known(path, installed);
    Some((product.and_then(|it| it.version), is_ours))
}

/// Whether the file at `path` is provably one of SixM: it says so, or the launcher installed it.
#[cfg(feature = "install")]
pub(crate) fn is_ours(path: &Path, installed: &[FileDigest]) -> bool {
    let product = pe::product(path).ok().flatten();
    product.is_some_and(|it| it.name == PRODUCT) || is_known(path, installed)
}

fn is_known(path: &Path, installed: &[FileDigest]) -> bool {
    FileDigest::of_file(path).is_ok_and(|it| installed.contains(&it))
}

/// What the loader loads from `folder`, in its order.
fn mods_in(folder: &Path) -> Result<Vec<PathBuf>> {
    let unreadable = |source| Error::ModsFolder {
        path: folder.to_owned(),
        source,
    };
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(unreadable(error)),
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry.map_err(unreadable)?.path();
        let is_mod = path
            .extension()
            .is_some_and(|it| it.eq_ignore_ascii_case("dll") || it.eq_ignore_ascii_case("asi"));
        if is_mod && path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn lowercase_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().to_ascii_lowercase()
}
