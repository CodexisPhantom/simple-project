//! Resource packages: the package root, resolved file list, per-file hashes and digest.
//!
//! A package loaded from a directory is represented by [`ResourcePackage`]. `files` contains every
//! path the manifest declares (shared/client/server scripts, `files` and `ui_page`), deduplicated
//! and sorted; the manifest raw bytes are kept separately and included in the digest as the
//! `resource.toml` entry by [`digest`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::error::Result;
use crate::manifest::Manifest;
use camino::{Utf8Path, Utf8PathBuf};

pub mod digest;
pub mod loader;

pub use digest::{Digest, Entry};
pub use loader::{load_dir, load_dir_with_config};

/// A package file entry: path relative to the package root, size and SHA-256.
pub type PackageFile = Entry;

/// The validated root directory of a resource package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageRoot {
    path: PathBuf,
}

impl PackageRoot {
    /// Wrap an already canonical root path.
    pub(crate) fn from_canonical(path: PathBuf) -> Self {
        Self { path }
    }

    /// The root directory path.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// A loaded resource package: manifest, root, resolved files and package digest.
#[derive(Debug, Clone, PartialEq)]
pub struct ResourcePackage {
    /// Parsed and validated manifest.
    pub manifest: Manifest,
    /// Package root directory.
    pub root: PackageRoot,
    /// SHA-256 over the canonical entry list including the manifest raw bytes.
    pub digest: Digest,
    /// Resolved package files (excluding `resource.toml`, which is represented by `manifest_raw`).
    pub files: Vec<PackageFile>,
    /// Raw `resource.toml` bytes used for the digest and future signing.
    pub manifest_raw: Vec<u8>,
    /// The contents of `files`, when the configuration says to keep them. Empty otherwise.
    pub contents: BTreeMap<Utf8PathBuf, Vec<u8>>,
}

impl ResourcePackage {
    /// The paths of resolved package files in canonical sorted order.
    pub fn file_paths(&self) -> Vec<&Utf8PathBuf> {
        self.files.iter().map(|file| &file.path).collect()
    }

    /// The contents of a file of the package, which have to be those it was loaded with. `None`
    /// when the manifest does not name the file.
    pub fn read(&self, path: &str) -> Option<Result<Vec<u8>>> {
        if let Some(kept) = self.contents.get(Utf8Path::new(path)) {
            return Some(Ok(kept.clone()));
        }
        let file = self.files.iter().find(|file| file.path == path)?;
        Some(digest::read_again(self.root.path(), file))
    }
}
