//! Package digest over the canonical entry list and the package path rules.
//!
//! The digest covers the canonical entry list `(path, sha256, size)`, with the manifest's raw bytes
//! included as the `resource.toml` entry ([scripting.md §3 Data], [security.md §10]). Each entry is
//! encoded unambiguously as:
//!
//! ```text
//! path_len: u32 little-endian | path: UTF-8 | sha256: 32 bytes | size: u64 little-endian
//! ```
//!
//! The digest is SHA-256 over the SHA-256 of each encoded entry ([`leaf`]), in ascending order. So
//! somebody who gets only a part of the files checks them against the signed digest with nothing
//! but the hashes of the other entries, which name neither a path nor what is in the file.
//!
//! Paths are canonical package-relative paths: never absolute, never containing `..`, `.`, an empty
//! component, a backslash, a drive prefix or a NUL byte. Links are rejected when a path is resolved
//! against a package directory. Sorting and rejecting duplicate entries makes the digest independent
//! of directory enumeration and archive order.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use camino::{Utf8Component, Utf8Path, Utf8PathBuf};
use sha2::{Digest as _, Sha256};

use crate::error::{Error, Result};

/// The path of the manifest inside every package.
pub const MANIFEST_ENTRY_PATH: &str = "resource.toml";

/// A 32-byte SHA-256 digest.
pub type Digest = [u8; 32];

/// One entry of the canonical package entry list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Canonical package-relative path.
    pub path: Utf8PathBuf,
    /// SHA-256 of the file bytes.
    pub sha256: [u8; 32],
    /// File size in bytes.
    pub size: u64,
}

impl Entry {
    /// Construct an entry from a precomputed hash and size, validating the path.
    pub fn new(path: impl AsRef<str>, sha256: [u8; 32], size: u64) -> Result<Self> {
        let path = canonicalize_path(path.as_ref()).map_err(|reason| Error::InvalidPath {
            path: path.as_ref().to_owned(),
            reason,
        })?;
        Ok(Self { path, sha256, size })
    }

    /// Construct an entry by hashing `bytes` under `path`.
    pub fn from_bytes(path: impl AsRef<str>, bytes: &[u8]) -> Result<Self> {
        let path = canonicalize_path(path.as_ref()).map_err(|reason| Error::InvalidPath {
            path: path.as_ref().to_owned(),
            reason,
        })?;
        Ok(Self {
            path,
            sha256: sha256(bytes),
            size: bytes.len() as u64,
        })
    }
}

/// SHA-256 of a byte slice.
pub fn sha256(bytes: &[u8]) -> Digest {
    Sha256::digest(bytes).into()
}

/// Lower-case hex encoding of a digest.
pub fn hex_encode(digest: &Digest) -> String {
    let mut output = String::with_capacity(64);
    for byte in digest {
        let _ = write!(&mut output, "{byte:02x}");
    }
    output
}

/// Validate and return a canonical package-relative path.
pub fn canonicalize_path(path: &str) -> std::result::Result<Utf8PathBuf, String> {
    if path.is_empty() {
        return Err("path is empty".to_owned());
    }
    if u32::try_from(path.len()).is_err() {
        return Err("path is longer than u32::MAX bytes".to_owned());
    }
    if path.contains('\0') {
        return Err("path contains a NUL byte".to_owned());
    }
    if path.contains('\\') {
        return Err("backslashes are not allowed in package paths".to_owned());
    }
    if path.contains(':') {
        return Err("drive prefixes and `:` are not allowed in package paths".to_owned());
    }
    if path.starts_with('/') {
        return Err("absolute paths are not allowed".to_owned());
    }
    let utf8_path = Utf8Path::new(path);
    if utf8_path.is_absolute() {
        return Err("absolute paths are not allowed".to_owned());
    }
    for segment in path.split('/') {
        if segment.is_empty() {
            return Err("empty path component".to_owned());
        }
        if segment == "." || segment == ".." {
            return Err(format!("path component `{segment}` is not allowed"));
        }
    }
    if !utf8_path
        .components()
        .all(|component| matches!(component, Utf8Component::Normal(_)))
    {
        return Err("path is not a canonical relative path".to_owned());
    }
    Ok(Utf8PathBuf::from(path))
}

/// Validate the path of a manually constructed entry and return the canonical spelling.
pub fn validate_entry(entry: &Entry) -> Result<()> {
    let canonical =
        canonicalize_path(entry.path.as_str()).map_err(|reason| Error::InvalidPath {
            path: entry.path.to_string(),
            reason,
        })?;
    if canonical != entry.path {
        return Err(Error::InvalidPath {
            path: entry.path.to_string(),
            reason: "path is not canonical".to_owned(),
        });
    }
    Ok(())
}

/// Build the canonical entry list: validate every file entry, add the `resource.toml` entry for
/// `manifest_raw`, sort by path and reject duplicate paths.
pub fn canonical_entry_list(manifest_raw: &[u8], files: &[Entry]) -> Result<Vec<Entry>> {
    let mut entries = Vec::with_capacity(files.len() + 1);
    for entry in files {
        validate_entry(entry)?;
        entries.push(entry.clone());
    }
    entries.push(Entry::from_bytes(MANIFEST_ENTRY_PATH, manifest_raw)?);
    entries.sort_by(|left, right| left.path.as_str().cmp(right.path.as_str()));
    reject_duplicates(&entries)?;
    Ok(entries)
}

/// Compute the package digest from the manifest raw bytes and the package file entries.
pub fn digest_package(manifest_raw: &[u8], files: &[Entry]) -> Result<Digest> {
    let entries = canonical_entry_list(manifest_raw, files)?;
    hash_canonical_entries(&entries)
}

/// Compute the digest from an already assembled entry list, validating paths and rejecting
/// duplicates. Order in the input does not matter; the list is sorted before hashing.
pub fn digest_entries(entries: &[Entry]) -> Result<Digest> {
    let mut entries = entries.to_vec();
    for entry in &entries {
        validate_entry(entry)?;
    }
    entries.sort_by(|left, right| left.path.as_str().cmp(right.path.as_str()));
    reject_duplicates(&entries)?;
    hash_canonical_entries(&entries)
}

fn reject_duplicates(entries: &[Entry]) -> Result<()> {
    for pair in entries.windows(2) {
        if pair[0].path == pair[1].path {
            return Err(Error::DuplicateEntry {
                path: pair[0].path.to_string(),
            });
        }
    }
    Ok(())
}

fn hash_canonical_entries(entries: &[Entry]) -> Result<Digest> {
    let leaves = entries.iter().map(leaf).collect::<Result<Vec<_>>>()?;
    Ok(digest_leaves(leaves))
}

/// The hash of one entry, which stands for it in the package digest.
pub fn leaf(entry: &Entry) -> Result<Digest> {
    let path = entry.path.as_str();
    let path_len = u32::try_from(path.len()).map_err(|_| Error::InvalidPath {
        path: path.to_owned(),
        reason: format!(
            "path is {} bytes, longer than the u32 digest encoding limit",
            path.len()
        ),
    })?;
    let mut hasher = Sha256::new();
    hasher.update(path_len.to_le_bytes());
    hasher.update(path.as_bytes());
    hasher.update(entry.sha256);
    hasher.update(entry.size.to_le_bytes());
    Ok(hasher.finalize().into())
}

/// The package digest from the hash of every entry, in any order.
pub fn digest_leaves(mut leaves: Vec<Digest>) -> Digest {
    leaves.sort_unstable();
    let mut hasher = Sha256::new();
    leaves.iter().for_each(|leaf| hasher.update(leaf));
    hasher.finalize().into()
}

/// Checks that every machine can store files with these paths side by side: Windows does not tell
/// `A` from `a`, reads `con.lua` as a device and drops a dot at the end.
pub fn check_portable<'a>(paths: impl Iterator<Item = &'a str>) -> Result<()> {
    let mut seen = BTreeSet::new();
    for path in paths {
        let invalid = |reason: &str| Error::InvalidPath {
            path: path.to_owned(),
            reason: reason.to_owned(),
        };
        if path.contains(['<', '>', '"', '|', '?', '*']) || path.chars().any(char::is_control) {
            return Err(invalid("a character is not allowed on Windows"));
        }
        for component in path.split('/') {
            if component.ends_with(['.', ' ']) {
                return Err(invalid("a name ends with a dot or a space"));
            }
            if is_device(component) {
                return Err(invalid("a name is one of a device on Windows"));
            }
        }
        if !seen.insert(path.to_lowercase()) {
            return Err(invalid("another path differs only in upper and lower case"));
        }
    }
    Ok(())
}

fn is_device(component: &str) -> bool {
    let stem = component.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_ascii_lowercase();
    let numbered = |name: &str| {
        let number = stem.strip_prefix(name);
        number.is_some_and(|it| it.chars().count() == 1 && !it.starts_with('0'))
    };
    let devices = ["con", "prn", "aux", "nul", "conin$", "conout$"];
    devices.contains(&stem.as_str()) || numbered("com") || numbered("lpt")
}

/// Resolve a validated package-relative path against `root`, rejecting links in any component and
/// non-regular files. Returns the full path and its on-disk size.
pub(crate) fn resolve_regular_file(root: &Path, path: &Utf8Path) -> Result<(PathBuf, u64)> {
    let canonical = canonicalize_path(path.as_str()).map_err(|reason| Error::InvalidPath {
        path: path.to_string(),
        reason,
    })?;
    let mut current = root.to_path_buf();
    let mut last_meta = None;
    for component in canonical.components() {
        let Utf8Component::Normal(part) = component else {
            return Err(Error::InvalidPath {
                path: path.to_string(),
                reason: "path is not a canonical relative path".to_owned(),
            });
        };
        current.push(part);
        let metadata = std::fs::symlink_metadata(&current).map_err(|source| Error::ReadFile {
            path: current.clone(),
            source,
        })?;
        if is_link(&metadata) {
            return Err(Error::LinkNotAllowed {
                path: path.to_string(),
            });
        }
        last_meta = Some(metadata);
    }
    let metadata = last_meta.ok_or_else(|| Error::InvalidPath {
        path: path.to_string(),
        reason: "path is empty".to_owned(),
    })?;
    if !metadata.file_type().is_file() {
        return Err(Error::NotAFile {
            path: path.to_string(),
        });
    }
    Ok((current, metadata.len()))
}

fn is_link(metadata: &std::fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        // FILE_ATTRIBUTE_REPARSE_POINT: rejects NTFS junctions and other reparse points too.
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

/// Reads the file of an entry again. What is in it now has to be what the digest was made of.
pub(crate) fn read_again(root: &Path, entry: &Entry) -> Result<Vec<u8>> {
    let (path, _) = resolve_regular_file(root, &entry.path)?;
    let bytes = std::fs::read(&path).map_err(|source| Error::ReadFile { path, source })?;
    if sha256(&bytes) != entry.sha256 {
        return Err(Error::ChangedOnDisk {
            path: entry.path.to_string(),
        });
    }
    Ok(bytes)
}

/// Read one package file from `root`, reject links and compute its entry.
pub fn read_entry(root: &Path, path: &Utf8Path) -> Result<Entry> {
    let (full_path, _) = resolve_regular_file(root, path)?;
    let bytes = std::fs::read(&full_path).map_err(|source| Error::ReadFile {
        path: full_path,
        source,
    })?;
    Entry::from_bytes(path.as_str(), &bytes)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use camino::Utf8Path;

    use super::{
        Entry, MANIFEST_ENTRY_PATH, canonical_entry_list, canonicalize_path, check_portable,
        digest_entries, digest_leaves, digest_package, leaf, read_entry,
    };
    use crate::error::Error;
    use crate::package::loader::load_dir;

    struct TempDir {
        path: std::path::PathBuf,
    }

    impl TempDir {
        fn new(tag: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos());
            let path = std::env::temp_dir().join(format!(
                "sixm-resources-{tag}-{}-{}-{nanos}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::SeqCst)
            ));
            std::fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    #[cfg(windows)]
    fn symlink_file(target: &std::path::Path, link: &std::path::Path) -> std::io::Result<()> {
        std::os::windows::fs::symlink_file(target, link)
    }

    #[cfg(not(windows))]
    fn symlink_file(target: &std::path::Path, link: &std::path::Path) -> std::io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    #[cfg(windows)]
    fn symlink_dir(target: &std::path::Path, link: &std::path::Path) -> std::io::Result<()> {
        std::os::windows::fs::symlink_dir(target, link)
    }

    #[cfg(not(windows))]
    fn symlink_dir(target: &std::path::Path, link: &std::path::Path) -> std::io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    #[test]
    fn rejects_parent_and_absolute_paths() {
        for bad in ["../evil.lua", "a/../../evil.lua", "/abs.lua", "C:/abs.lua"] {
            let err = canonicalize_path(bad).unwrap_err();
            assert!(
                err.contains("..") || err.contains("absolute") || err.contains("drive"),
                "{bad}: {err}"
            );
            let err = Entry::new(bad, [0; 32], 0).unwrap_err();
            assert!(err.to_string().contains("invalid package path"), "{err}");
        }
    }

    #[test]
    fn rejects_duplicate_entries() {
        let entry = Entry::from_bytes("client/main.lua", b"print('hi')").unwrap();
        let err = digest_entries(&[entry.clone(), entry]).unwrap_err();
        assert!(matches!(err, Error::DuplicateEntry { .. }), "{err}");
        assert!(err.to_string().contains("client/main.lua"), "{err}");

        let manifest_entry = Entry::from_bytes(MANIFEST_ENTRY_PATH, b"manifest").unwrap();
        let err = digest_package(b"manifest", &[manifest_entry]).unwrap_err();
        assert!(matches!(err, Error::DuplicateEntry { .. }), "{err}");
    }

    #[test]
    fn rejects_symlink_entries_and_symlink_directories() {
        let dir = TempDir::new("symlink");
        let target = dir.path.join("target.lua");
        std::fs::write(&target, b"print('target')").unwrap();
        let link = dir.path.join("link.lua");
        match symlink_file(&target, &link) {
            Ok(()) => {
                let err = read_entry(&dir.path, Utf8Path::new("link.lua")).unwrap_err();
                assert!(matches!(err, Error::LinkNotAllowed { .. }), "{err}");
                assert!(err.to_string().contains("links are not allowed"), "{err}");
            }
            Err(error) if cfg!(windows) => {
                // Unprivileged Windows may refuse file symlinks; the directory link below still
                // exercises the link rejection path.
                eprintln!("skipping file symlink fixture: {error}");
            }
            Err(error) => panic!("could not create symlink fixture: {error}"),
        }

        let real_dir = dir.path.join("real");
        std::fs::create_dir_all(&real_dir).unwrap();
        std::fs::write(real_dir.join("main.lua"), b"print('nested')").unwrap();
        let dir_link = dir.path.join("linked");
        if let Err(error) = symlink_dir(&real_dir, &dir_link) {
            if cfg!(windows) {
                let status = std::process::Command::new("cmd")
                    .args([
                        "/C",
                        "mklink",
                        "/J",
                        &dir_link.display().to_string(),
                        &real_dir.display().to_string(),
                    ])
                    .status()
                    .expect("run mklink /J");
                assert!(
                    status.success(),
                    "could not create junction fixture after {error}"
                );
            } else {
                panic!("could not create directory symlink fixture: {error}");
            }
        }
        let err = read_entry(&dir.path, Utf8Path::new("linked/main.lua")).unwrap_err();
        assert!(matches!(err, Error::LinkNotAllowed { .. }), "{err}");
    }

    #[test]
    fn digest_of_directory_equals_direct_entry_list() {
        let dir = TempDir::new("equal");
        let manifest_raw = b"manifest_version = 1\nname = \"phone\"\nversion = \"1.0.0\"\n\
client_scripts = [\"client/main.lua\"]\nfiles = [\"data/contacts.json\"]\n";
        std::fs::write(dir.path.join("resource.toml"), manifest_raw).unwrap();
        std::fs::create_dir_all(dir.path.join("client")).unwrap();
        std::fs::create_dir_all(dir.path.join("data")).unwrap();
        let client_bytes = b"print('phone')";
        let data_bytes = b"{\"contacts\":[]}";
        std::fs::write(dir.path.join("client").join("main.lua"), client_bytes).unwrap();
        std::fs::write(dir.path.join("data").join("contacts.json"), data_bytes).unwrap();

        let package = load_dir(&dir.path).expect("load package directory");
        assert_eq!(package.manifest_raw, manifest_raw);
        assert_eq!(package.files.len(), 2);

        let entries = vec![
            Entry::from_bytes("data/contacts.json", data_bytes).unwrap(),
            Entry::from_bytes("client/main.lua", client_bytes).unwrap(),
            Entry::from_bytes("resource.toml", manifest_raw).unwrap(),
        ];
        let direct = digest_entries(&entries).unwrap();
        assert_eq!(direct, package.digest);

        let files_only = vec![
            Entry::from_bytes("data/contacts.json", data_bytes).unwrap(),
            Entry::from_bytes("client/main.lua", client_bytes).unwrap(),
        ];
        assert_eq!(
            digest_package(manifest_raw, &files_only).unwrap(),
            package.digest
        );

        // Enumeration order is not allowed to matter.
        let reversed = [entries[2].clone(), entries[1].clone(), entries[0].clone()];
        assert_eq!(digest_entries(&reversed).unwrap(), package.digest);
    }

    #[test]
    fn canonical_entry_list_includes_manifest_raw_bytes() {
        let files = [Entry::from_bytes("a.lua", b"a").unwrap()];
        let entries = canonical_entry_list(b"manifest", &files).unwrap();
        assert_eq!(entries.len(), 2);
        let manifest = entries
            .iter()
            .find(|entry| entry.path.as_str() == MANIFEST_ENTRY_PATH)
            .expect("manifest entry present");
        assert_eq!(manifest.size, b"manifest".len() as u64);
        assert_eq!(manifest.sha256, super::sha256(b"manifest"));
        assert!(entries[0].path.as_str() < entries[1].path.as_str());
    }

    #[test]
    fn a_part_of_the_entries_and_the_hashes_of_the_others_give_the_digest() {
        let files = ["client.lua", "server.lua", "z.txt"];
        let files = files.map(|path| Entry::from_bytes(path, path.as_bytes()).unwrap());
        let digest = digest_entries(&files).unwrap();
        let known = [&files[2], &files[0]].map(|entry| leaf(entry).unwrap());
        let withheld = leaf(&files[1]).unwrap();
        assert_eq!(digest_leaves([&known[..], &[withheld]].concat()), digest);
        assert_ne!(digest_leaves(known.to_vec()), digest);
    }

    #[test]
    fn a_path_that_windows_cannot_store_is_found() {
        let check = |paths: &[&str]| check_portable(paths.iter().copied());
        check(&[
            "ui/index.html",
            "ui/console.lua",
            "com.lua",
            "com10.lua",
            "a.b/c",
        ])
        .unwrap();
        for bad in [
            "con",
            "ui/NUL.txt",
            "com1.lua",
            "lpt9",
            "a./b",
            "a ",
            "a?b",
            "a\u{1}",
            "aux .lua",
        ] {
            assert!(check(&[bad]).is_err(), "{bad}");
        }
        let error = check(&["ui/A.lua", "UI/a.lua"]).unwrap_err();
        assert!(
            error.to_string().contains("upper and lower case"),
            "{error}"
        );
    }

    #[test]
    fn digest_changes_when_manifest_or_file_bytes_change() {
        let file = Entry::from_bytes("client/main.lua", b"one").unwrap();
        let revision = Entry::from_bytes("client/main.lua", b"two").unwrap();
        assert_ne!(
            digest_package(b"manifest-a", std::slice::from_ref(&file)).unwrap(),
            digest_package(b"manifest-b", &[file]).unwrap()
        );
        assert_ne!(
            digest_package(
                b"manifest-a",
                &[Entry::from_bytes("client/main.lua", b"one").unwrap()]
            )
            .unwrap(),
            digest_package(b"manifest-a", &[revision]).unwrap()
        );
    }
}
