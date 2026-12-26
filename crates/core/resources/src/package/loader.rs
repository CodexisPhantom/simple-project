//! Loading a package from a directory and resolving its file list.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use camino::{Utf8Path, Utf8PathBuf};

use crate::config::Config;
use crate::error::{Error, Result};
use crate::manifest::{MAX_MANIFEST_BYTES, Manifest};
use crate::transfer::Advert;

use super::digest::{self, Entry, MANIFEST_ENTRY_PATH};
use super::{PackageFile, PackageRoot, ResourcePackage};

/// Load a package from a directory using the default caps ([`Config::default`]).
pub fn load_dir(root: &Path) -> Result<ResourcePackage> {
    load_dir_with_config(root, &Config::default())
}

/// Load a package from a directory with explicit caps and paths.
pub fn load_dir_with_config(root: &Path, config: &Config) -> Result<ResourcePackage> {
    let metadata = std::fs::metadata(root).map_err(|source| Error::ReadFile {
        path: root.to_path_buf(),
        source,
    })?;
    if !metadata.is_dir() {
        return Err(Error::NotADirectory {
            path: root.display().to_string(),
        });
    }
    let canonical_root = std::fs::canonicalize(root).map_err(|source| Error::ReadFile {
        path: root.to_path_buf(),
        source,
    })?;
    let package_root = PackageRoot::from_canonical(canonical_root.clone());

    let manifest_path = Utf8Path::new(MANIFEST_ENTRY_PATH);
    let (full_manifest_path, metadata_size) =
        digest::resolve_regular_file(&canonical_root, manifest_path).map_err(
            |error| match error {
                Error::ReadFile { source, .. } => Error::Manifest {
                    key: "manifest".to_owned(),
                    reason: format!("{MANIFEST_ENTRY_PATH} is missing or unreadable: {source}"),
                },
                other => other,
            },
        )?;
    let manifest_cap = config.max_manifest_bytes.min(MAX_MANIFEST_BYTES);
    if usize::try_from(metadata_size).map_or(true, |size| size > manifest_cap) {
        return Err(Error::ManifestTooLarge {
            size: usize::try_from(metadata_size).unwrap_or(usize::MAX),
            max: manifest_cap,
        });
    }
    let manifest_raw = std::fs::read(&full_manifest_path).map_err(|source| Error::ReadFile {
        path: full_manifest_path,
        source,
    })?;
    if manifest_raw.len() > manifest_cap {
        return Err(Error::ManifestTooLarge {
            size: manifest_raw.len(),
            max: manifest_cap,
        });
    }
    assemble(
        package_root,
        manifest_raw,
        config,
        config.keep_contents,
        |path| read_declared_file(&canonical_root, path, config),
    )
}

/// A client's part of a package as it is in a folder: the folder, the manifest and its bytes, and
/// the other files.
type Read = (PathBuf, Manifest, Vec<u8>, Vec<PackageFile>);

/// Reads the folder `root`, which has to hold `entries`: the manifest, and exactly the files it
/// names for a client, each as its entry has it.
pub(crate) fn read_client(root: &Path, entries: &[PackageFile]) -> Result<Read> {
    let mut manifest_raw = Vec::new();
    let mut files = Vec::with_capacity(entries.len());
    let root = std::fs::canonicalize(root)?;
    for entry in entries {
        let bytes = digest::read_again(&root, entry)?;
        if entry.path == MANIFEST_ENTRY_PATH {
            manifest_raw = bytes;
        } else {
            files.push(entry.clone());
        }
    }
    let manifest = Manifest::parse_bytes(&manifest_raw)?;
    if manifest.client_paths() != files.iter().map(|file| file.path.as_path()).collect() {
        return Err(Error::Manifest {
            key: "files".to_owned(),
            reason: "they are not those that were advertised".to_owned(),
        });
    }
    Ok((root, manifest, manifest_raw, files))
}

/// The part of a package that a client has in the folder `root`. Every file has to be the one of
/// `advert`, and the manifest has to name exactly those.
pub(crate) fn load_client(root: &Path, advert: &Advert) -> Result<ResourcePackage> {
    let (root, manifest, manifest_raw, files) = read_client(root, &advert.files)?;
    let invalid = |key: &str, reason: &str| Error::Manifest {
        key: key.to_owned(),
        reason: reason.to_owned(),
    };
    if (&manifest.name, &manifest.version) != (&advert.name, &advert.version) {
        return Err(invalid("name", "it is another package than advertised"));
    }
    if manifest.declared_paths().len() - files.len() != advert.withheld.len() {
        return Err(invalid(
            "server_scripts",
            "it has other files than advertised",
        ));
    }
    Ok(ResourcePackage {
        manifest,
        root: PackageRoot::from_canonical(root),
        digest: advert.digest,
        files,
        manifest_raw,
        contents: BTreeMap::new(),
    })
}

/// The package whose files are `files`, which have to be exactly those its manifest names.
pub(crate) fn from_memory(
    root: PackageRoot,
    manifest_raw: Vec<u8>,
    mut files: BTreeMap<Utf8PathBuf, &[u8]>,
    config: &Config,
) -> Result<ResourcePackage> {
    if manifest_raw.len() > config.max_manifest_bytes.min(MAX_MANIFEST_BYTES) {
        return Err(Error::ManifestTooLarge {
            size: manifest_raw.len(),
            max: config.max_manifest_bytes.min(MAX_MANIFEST_BYTES),
        });
    }
    let package = assemble(root, manifest_raw, config, true, |path| {
        let bytes = files.remove(path).ok_or_else(|| Error::ReadFile {
            path: path.into(),
            source: std::io::ErrorKind::NotFound.into(),
        })?;
        check_size(path, bytes.len() as u64, config)?;
        Ok((Entry::from_bytes(path.as_str(), bytes)?, bytes.to_vec()))
    })?;
    match files.pop_first() {
        Some((path, _)) => Err(Error::InvalidPath {
            path: path.into_string(),
            reason: format!("{MANIFEST_ENTRY_PATH} does not name it"),
        }),
        None => Ok(package),
    }
}

/// Makes the package of a manifest, with what `read` gives for the files it names.
fn assemble(
    root: PackageRoot,
    manifest_raw: Vec<u8>,
    config: &Config,
    keep_contents: bool,
    mut read: impl FnMut(&Utf8Path) -> Result<(Entry, Vec<u8>)>,
) -> Result<ResourcePackage> {
    let manifest = Manifest::parse_bytes(&manifest_raw)?;

    let mut declared: BTreeMap<&Utf8Path, &'static str> = BTreeMap::new();
    for (key, paths) in [
        ("shared_scripts", &manifest.shared_scripts),
        ("client_scripts", &manifest.client_scripts),
        ("server_scripts", &manifest.server_scripts),
        ("files", &manifest.files),
    ] {
        for path in paths {
            declared.entry(path.as_path()).or_insert(key);
        }
    }
    if let Some(page) = &manifest.ui_page {
        declared.entry(page.as_path()).or_insert("ui_page");
    }
    if declared.len() > config.max_package_files {
        return Err(Error::TooManyFiles {
            count: declared.len(),
            max: config.max_package_files,
        });
    }

    let mut files: Vec<Entry> = Vec::with_capacity(declared.len());
    let mut contents = BTreeMap::new();
    let mut total_size: u64 = 0;
    for (path, key) in declared {
        let entry = match read(path) {
            Ok((entry, bytes)) => {
                if keep_contents {
                    contents.insert(path.to_owned(), bytes);
                }
                entry
            }
            Err(Error::ReadFile { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                return Err(Error::Manifest {
                    key: key.to_owned(),
                    reason: format!("path `{path}`: {source}"),
                });
            }
            Err(error) => return Err(error),
        };
        total_size = total_size.saturating_add(entry.size);
        if total_size > config.max_package_bytes {
            return Err(Error::PackageTooLarge {
                size: total_size,
                max: config.max_package_bytes,
            });
        }
        files.push(entry);
    }
    files.sort_by(|left, right| left.path.as_str().cmp(right.path.as_str()));

    let digest = digest::digest_package(&manifest_raw, &files)?;
    Ok(ResourcePackage {
        manifest,
        root,
        digest,
        files,
        manifest_raw,
        contents,
    })
}

fn read_declared_file(root: &Path, path: &Utf8Path, config: &Config) -> Result<(Entry, Vec<u8>)> {
    let (full_path, size) = digest::resolve_regular_file(root, path)?;
    check_size(path, size, config)?;
    let bytes = std::fs::read(&full_path).map_err(|source| Error::ReadFile {
        path: full_path,
        source,
    })?;
    check_size(path, bytes.len() as u64, config)?;
    Ok((Entry::from_bytes(path.as_str(), &bytes)?, bytes))
}

fn check_size(path: &Utf8Path, size: u64, config: &Config) -> Result<()> {
    if size > config.max_file_bytes {
        return Err(Error::FileTooLarge {
            path: path.to_string(),
            size,
            max: config.max_file_bytes,
        });
    }
    Ok(())
}

/// Resolve a manifest file list path to an entry using an explicit root (helper for tests and
/// future archive loading).
pub fn resolve_file(root: &Path, path: &Utf8Path) -> Result<Entry> {
    digest::read_entry(root, path)
}

/// The sorted paths a manifest declares, used by archive/pack tools.
pub fn declared_paths(manifest: &Manifest) -> Vec<Utf8PathBuf> {
    manifest.declared_paths().into_iter().cloned().collect()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::load_dir;
    use crate::config::Config;
    use crate::error::Error;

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
                "sixm-resources-loader-{tag}-{}-{}-{nanos}",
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

    #[test]
    fn resolves_file_list_once_and_sorts_it() {
        let dir = TempDir::new("resolve");
        let manifest = "manifest_version = 1\nname = \"phone\"\nversion = \"1.0.0\"\n\
shared_scripts = [\"shared/config.lua\"]\n\
client_scripts = [\"client/ui.lua\", \"client/main.lua\"]\n\
server_scripts = [\"server/main.lua\"]\n\
files = [\"ui/index.html\", \"data/contacts.json\"]\n\
ui_page = \"ui/index.html\"\n";
        std::fs::write(dir.path.join("resource.toml"), manifest).unwrap();
        for (path, bytes) in [
            ("shared/config.lua", b"config".as_slice()),
            ("client/main.lua", b"main".as_slice()),
            ("client/ui.lua", b"ui".as_slice()),
            ("server/main.lua", b"server".as_slice()),
            ("ui/index.html", b"<html></html>".as_slice()),
            ("data/contacts.json", b"[]".as_slice()),
        ] {
            let full = dir.path.join(path);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(full, bytes).unwrap();
        }
        let package = load_dir(&dir.path).unwrap();
        let paths: Vec<_> = package
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(
            paths,
            [
                "client/main.lua",
                "client/ui.lua",
                "data/contacts.json",
                "server/main.lua",
                "shared/config.lua",
                "ui/index.html"
            ]
        );
        assert_eq!(package.file_paths().len(), 6);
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
    fn root_that_is_not_a_directory_is_rejected() {
        let dir = TempDir::new("not-dir");
        let file = dir.path.join("package.toml");
        std::fs::write(&file, b"not a directory").unwrap();
        let err = load_dir(&file).unwrap_err();
        assert!(matches!(err, Error::NotADirectory { .. }), "{err}");
        assert!(err.to_string().contains("not a directory"), "{err}");
    }

    #[test]
    fn declared_file_errors_keep_their_variant() {
        let dir = TempDir::new("variants");

        std::fs::write(
            dir.path.join("resource.toml"),
            "manifest_version = 1\nname = \"phone\"\nversion = \"1.0.0\"\nfiles = [\"data\"]\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path.join("data")).unwrap();
        let err = load_dir(&dir.path).unwrap_err();
        assert!(matches!(err, Error::NotAFile { .. }), "{err}");

        std::fs::write(
            dir.path.join("resource.toml"),
            "manifest_version = 1\nname = \"phone\"\nversion = \"1.0.0\"\nfiles = [\"big.bin\"]\n",
        )
        .unwrap();
        std::fs::write(dir.path.join("big.bin"), b"1234").unwrap();
        let config = Config {
            max_file_bytes: 3,
            ..Config::default()
        };
        let err = super::load_dir_with_config(&dir.path, &config).unwrap_err();
        assert!(matches!(err, Error::FileTooLarge { .. }), "{err}");
        assert!(err.to_string().contains("big.bin"), "{err}");

        std::fs::write(
            dir.path.join("resource.toml"),
            "manifest_version = 1\nname = \"phone\"\nversion = \"1.0.0\"\nfiles = [\"linked/main.lua\"]\n",
        )
        .unwrap();
        let real = dir.path.join("real");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("main.lua"), b"print('ok')").unwrap();
        let link = dir.path.join("linked");
        if let Err(error) = symlink_dir(&real, &link) {
            if cfg!(windows) {
                let status = std::process::Command::new("cmd")
                    .args([
                        "/C",
                        "mklink",
                        "/J",
                        &link.display().to_string(),
                        &real.display().to_string(),
                    ])
                    .status()
                    .expect("run mklink /J");
                assert!(
                    status.success(),
                    "could not create junction fixture after {error}"
                );
            } else {
                panic!("could not create symlink fixture: {error}");
            }
        }
        let err = load_dir(&dir.path).unwrap_err();
        assert!(matches!(err, Error::LinkNotAllowed { .. }), "{err}");
    }

    #[test]
    fn missing_declared_file_names_the_manifest_key() {
        let dir = TempDir::new("missing");
        std::fs::write(
            dir.path.join("resource.toml"),
            "manifest_version = 1\nname = \"phone\"\nversion = \"1.0.0\"\n\
client_scripts = [\"client/missing.lua\"]\n",
        )
        .unwrap();
        let err = load_dir(&dir.path).unwrap_err();
        assert!(matches!(err, Error::Manifest { .. }), "{err}");
        assert!(err.to_string().contains("client_scripts"), "{err}");
        assert!(err.to_string().contains("client/missing.lua"), "{err}");
    }

    #[test]
    fn enforces_configured_file_and_package_caps() {
        let dir = TempDir::new("caps");
        std::fs::write(
            dir.path.join("resource.toml"),
            "manifest_version = 1\nname = \"phone\"\nversion = \"1.0.0\"\nfiles = [\"a.bin\", \"b.bin\"]\n",
        )
        .unwrap();
        std::fs::write(dir.path.join("a.bin"), b"1234").unwrap();
        std::fs::write(dir.path.join("b.bin"), b"5678").unwrap();

        let config = Config {
            max_file_bytes: 3,
            ..Config::default()
        };
        let err = super::load_dir_with_config(&dir.path, &config).unwrap_err();
        assert!(matches!(err, Error::FileTooLarge { .. }), "{err}");
        assert!(err.to_string().contains("a.bin"), "{err}");
        assert!(err.to_string().contains("cap"), "{err}");

        let config = Config {
            max_package_bytes: 7,
            ..Config::default()
        };
        let err = super::load_dir_with_config(&dir.path, &config).unwrap_err();
        assert!(matches!(err, Error::PackageTooLarge { .. }), "{err}");

        let config = Config {
            max_package_files: 1,
            ..Config::default()
        };
        let err = super::load_dir_with_config(&dir.path, &config).unwrap_err();
        assert!(matches!(err, Error::TooManyFiles { .. }), "{err}");
    }
}
