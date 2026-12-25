//! The client that is a mod package of the layer: PengVIn's library, its helper program and
//! `mod.toml`, in a folder of its own in the mods folder (launcher.md §5).
//!
//! Each file is written beside its place and renamed over the old one, so a running game keeps what it
//! has mapped, and a link at a name of ours is replaced and never followed. Whether the game is closed
//! is for the caller to find out first. `mod.toml` is shared with the player: the keys that say what
//! the package is are ours, every other one stays.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use semver::Version;
use toml_edit::{DocumentMut, value};

use crate::digest::FileDigest;
use crate::error::{Error, Result};
use crate::install::{
    Download, InstallPlan, Installed, Removed, expect, failed, prepare, stage, with_retries,
};
use crate::locate::ModsFolders;

/// The program beside the library.
pub const HELPER: &str = "sixm-net-helper";
/// What tells PengVIn about the package.
pub const MOD_FILE: &str = "mod.toml";
/// The name of our folder, which is what PengVIn calls the mod.
const ID: &str = "sixm";
/// The keys of `mod.toml` that are ours. `enabled` is the player's, see [`switch_on`].
const OWNED: [&str; 5] = ["name", "version", "library", "abi", "network"];

/// The three files of the package, downloaded. They move together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    /// The library that PengVIn loads.
    pub library: Download,
    /// The program beside it.
    pub helper: Download,
    /// The `mod.toml` of this version.
    pub manifest: Download,
}

/// Refuses a processor that PengVIn's client is not built for; `arch` is [`std::env::consts::ARCH`].
pub fn require_processor(arch: &str) -> Result<()> {
    match arch {
        "x86_64" => Ok(()),
        other => Err(Error::WrongProcessor(other.to_owned())),
    }
}

/// Installs `package`. Everything is written and checked before anything is replaced, and a
/// `mod.toml` of the player that cannot be read stops it all.
pub fn install(folders: &ModsFolders, package: &Package) -> Result<Installed> {
    let folder = &folders.install;
    if let Some(mods) = folder.parent() {
        fs::create_dir_all(mods).map_err(|source| failed(mods, source))?;
    }
    unlink(folder)?;
    prepare(folder)?;
    let target = folder.join(MOD_FILE);
    unlink(&target)?;
    let theirs = read(&target)?;

    let plan = |name: &str| {
        let file = |ending: &str| folder.join(format!("{name}{ending}"));
        InstallPlan {
            target: file(""),
            staged: file(".part"),
            backup: file(".old"),
        }
    };
    let library = plan(folders.client.library());
    let helper = plan(HELPER);
    let manifest = plan(MOD_FILE);
    let replaced = stage(&library, &package.library)
        .and_then(|()| stage(&helper, &package.helper))
        .and_then(|()| {
            let new = downloaded(&package.manifest)?;
            executable(&helper.staged)?;
            write_new(&manifest.staged, &merged(theirs, &new))?;
            // `mod.toml` last: until then it describes what was there.
            for it in [&library, &helper, &manifest] {
                let rename = || fs::rename(&it.staged, &it.target);
                with_retries(rename).map_err(|source| failed(&it.target, source))?;
            }
            Ok(())
        });
    if let Err(error) = replaced {
        for it in [library, helper, manifest] {
            // It cannot fail in a way that says more than the error at hand.
            let _ = fs::remove_file(it.staged);
        }
        return Err(error);
    }
    Ok(Installed {
        path: library.target,
        version: package.library.version.clone(),
        sha256: package.library.sha256,
    })
}

/// Whether the package in place is this one.
pub fn is_current(
    folders: &ModsFolders,
    version: &Version,
    library: FileDigest,
    helper: FileDigest,
) -> bool {
    let is = |path: PathBuf, digest| FileDigest::of_file(&path).is_ok_and(|it| it == digest);
    let manifest = read(&folders.install.join(MOD_FILE)).ok().flatten();
    let named = manifest.and_then(|it| it.get("version")?.as_str()?.parse().ok());
    named.as_ref() == Some(version)
        && is(folders.library(), library)
        && is(folders.install.join(HELPER), helper)
}

/// What a start through SixM did about a mod that the player has switched off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SwitchedOn {
    /// It was on.
    Already,
    /// It was off and is on now.
    Now,
    /// PengVIn's own list cannot be read. It is its file, so it stays as it is, and it may keep
    /// the mod off.
    ListUnread(PathBuf),
}

/// Switches the mod on when the player has it off, in `mod.toml` or in PengVIn's own list, which
/// counts first. Only a start through SixM does this. Of the list only our key changes.
pub fn switch_on(folders: &ModsFolders) -> Result<SwitchedOn> {
    let mut done = SwitchedOn::Already;
    let manifest = folders.install.join(MOD_FILE);
    if let Some(mut it) = read(&manifest)?
        && it.get("enabled").and_then(|it| it.as_bool()) == Some(false)
    {
        it["enabled"] = value(true);
        replace(&manifest, &it.to_string())?;
        done = SwitchedOn::Now;
    }
    let Some(mods) = folders.install.parent() else {
        return Ok(done);
    };
    let state = mods.join(".pengvin/state.toml");
    let mut list = match read(&state) {
        Ok(Some(list)) => list,
        Ok(None) => return Ok(done),
        Err(error) => {
            tracing::warn!(%error, "PengVIn's list of mods is left as it is");
            return Ok(SwitchedOn::ListUnread(state));
        }
    };
    if let Some(enabled) = list
        .get_mut("enabled")
        .and_then(|it| it.as_table_like_mut())
        && enabled.get(ID).and_then(|it| it.as_bool()) == Some(false)
    {
        enabled.insert(ID, value(true));
        replace(&state, &list.to_string())?;
        done = SwitchedOn::Now;
    }
    Ok(done)
}

/// Removes the package: our three files, and the folder if nothing else is in it. A link in the
/// place of the folder goes, and what it leads to stays.
pub fn uninstall(folders: &ModsFolders) -> Result<Removed> {
    let folder = &folders.install;
    let mut result = Removed::default();
    if folder.is_symlink() {
        unlink(folder)?;
        result.removed.push(folder.clone());
        return Ok(result);
    }
    for name in [folders.client.library(), HELPER, MOD_FILE] {
        for ending in ["", ".part"] {
            let path = folder.join(format!("{name}{ending}"));
            match fs::remove_file(&path) {
                Ok(()) => result.removed.push(path),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(failed(&path, error)),
            }
        }
    }
    // With something else in it the folder stays.
    let _ = fs::remove_dir(folder);
    result.removed.sort();
    Ok(result)
}

/// Removes a link at `path`, and nothing else.
fn unlink(path: &Path) -> Result<()> {
    if path.is_symlink() {
        fs::remove_file(path).map_err(|source| failed(path, source))?;
    }
    Ok(())
}

fn unreadable(path: &Path, why: impl ToString) -> Error {
    Error::ModFile {
        path: path.to_owned(),
        reason: why.to_string(),
    }
}

/// The TOML file at `path`; None without one.
fn read(path: &Path) -> Result<Option<DocumentMut>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unreadable(path, error)),
    };
    text.parse()
        .map(Some)
        .map_err(|error| unreadable(path, error))
}

/// The `mod.toml` that was downloaded, checked once more.
fn downloaded(download: &Download) -> Result<DocumentMut> {
    let path = &download.path;
    let bytes = fs::read(path).map_err(|source| failed(path, source))?;
    expect(path, download.sha256, FileDigest::of(&bytes))?;
    let text = String::from_utf8_lossy(&bytes);
    text.parse().map_err(|error| unreadable(path, error))
}

/// The player's file with our keys of the new one, and what it has that theirs does not.
fn merged(theirs: Option<DocumentMut>, new: &DocumentMut) -> String {
    let Some(mut theirs) = theirs else {
        return new.to_string();
    };
    for key in OWNED {
        match new.get(key) {
            Some(item) => theirs[key] = item.clone(),
            None => drop(theirs.remove(key)),
        }
    }
    for (key, item) in new.iter() {
        if !theirs.contains_key(key) {
            theirs[key] = item.clone();
        }
    }
    theirs.to_string()
}

/// Writes a file that is not there yet; a link at its name goes first.
fn write_new(path: &Path, text: &str) -> Result<()> {
    let write = || {
        match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()
    };
    write().map_err(|source| failed(path, source))
}

fn replace(path: &Path, text: &str) -> Result<()> {
    let mut staged = path.as_os_str().to_owned();
    staged.push(".part");
    let staged = PathBuf::from(staged);
    write_new(&staged, text)?;
    fs::rename(&staged, path).map_err(|source| failed(path, source))
}

#[cfg(unix)]
fn executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = fs::Permissions::from_mode(0o755);
    fs::set_permissions(path, mode).map_err(|source| failed(path, source))
}

/// Windows has no such bit, and no PengVIn either.
#[cfg(not(unix))]
fn executable(_: &Path) -> Result<()> {
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;
    use crate::layer::ClientFiles;

    const MOD: &str = "name = \"SixM\"\nversion = \"0.3.0\"\nlibrary = \"libsixm_client_pengvin.so\"\nenabled = true\nabi = \"1.4\"\n";

    /// An empty mods folder, and the three files as they were downloaded.
    fn made(name: &str) -> (ModsFolders, Package, PathBuf) {
        let root = std::env::temp_dir().join(format!("sixm-package-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("updates")).expect("folders");
        let download = |file: &str, text: &str| {
            let path = root.join("updates").join(file);
            fs::write(&path, text).expect("a file");
            Download {
                sha256: FileDigest::of(text.as_bytes()),
                version: Version::new(0, 3, 0),
                path,
            }
        };
        let package = Package {
            library: download("library", "a library"),
            helper: download("helper", "a helper"),
            manifest: download("mod", MOD),
        };
        let folders = ModsFolders {
            folders: vec![root.join("mods")],
            install: root.join("mods/sixm"),
            client: ClientFiles::Pengvin,
        };
        (folders, package, root)
    }

    fn current(folders: &ModsFolders, package: &Package) -> bool {
        let (library, helper) = (package.library.sha256, package.helper.sha256);
        is_current(folders, &package.library.version, library, helper)
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).expect("a file").permissions().mode() & 0o777
    }

    #[test]
    fn three_files_go_in_and_out_again() {
        let (folders, package, _) = made("in-and-out");
        assert!(!current(&folders, &package));
        let installed = install(&folders, &package).expect("installed");
        assert_eq!(installed.path, folders.library());
        assert!(current(&folders, &package));
        assert_eq!(mode(&folders.install.join(HELPER)) & 0o111, 0o111);
        let manifest = folders.install.join(MOD_FILE);
        assert_eq!(fs::read_to_string(manifest).expect("a file"), MOD);
        assert_eq!(uninstall(&folders).expect("removed").removed.len(), 3);
        assert!(!folders.install.exists());
    }

    #[test]
    fn what_the_player_wrote_stays_and_an_update_switches_nothing_on() {
        let (folders, package, root) = made("theirs");
        fs::create_dir_all(&folders.install).expect("folders");
        let manifest = folders.install.join(MOD_FILE);
        let theirs = "# mine\nversion = \"0.1.0\"\nenabled = false\nnetwork = true\nnote = \"x\"\n";
        fs::write(&manifest, theirs).expect("a file");
        let state = root.join("mods/.pengvin/state.toml");
        fs::create_dir_all(state.parent().expect("a folder")).expect("folders");
        fs::write(&state, "[enabled]\nsixm = false\nother = false\n").expect("a file");

        install(&folders, &package).expect("installed");
        let merged = fs::read_to_string(&manifest).expect("a file");
        for line in [
            "# mine",
            "version = \"0.3.0\"",
            "enabled = false",
            "note = \"x\"",
        ] {
            assert!(merged.contains(line), "`{line}` is not in\n{merged}");
        }
        assert!(
            !merged.contains("network"),
            "a key of ours that is gone\n{merged}"
        );

        // A start through SixM does, in both places.
        assert_eq!(switch_on(&folders).expect("switched on"), SwitchedOn::Now);
        let on = fs::read_to_string(&manifest).expect("a file");
        assert!(on.contains("enabled = true"), "{on}");
        let state = fs::read_to_string(&state).expect("a file");
        assert_eq!(state, "[enabled]\nsixm = true\nother = false\n");
        assert_eq!(switch_on(&folders).expect("on"), SwitchedOn::Already);
    }

    #[test]
    fn a_list_of_pengvin_that_cannot_be_read_is_left_and_named() {
        let (folders, package, root) = made("list");
        install(&folders, &package).expect("installed");
        let state = root.join("mods/.pengvin/state.toml");
        fs::create_dir_all(state.parent().expect("a folder")).expect("folders");
        fs::write(&state, "[enabled\n").expect("a file");
        let done = switch_on(&folders).expect("the start goes on");
        assert_eq!(done, SwitchedOn::ListUnread(state.clone()));
        assert_eq!(fs::read_to_string(state).expect("a file"), "[enabled\n");
    }

    #[test]
    fn a_file_of_the_player_that_cannot_be_read_stops_it_all() {
        let (folders, package, _) = made("broken");
        fs::create_dir_all(&folders.install).expect("folders");
        let manifest = folders.install.join(MOD_FILE);
        fs::write(&manifest, "enabled = ").expect("a file");
        let refused = install(&folders, &package);
        assert!(matches!(refused, Err(Error::ModFile { .. })), "{refused:?}");
        assert!(matches!(switch_on(&folders), Err(Error::ModFile { .. })));
        assert_eq!(fs::read_to_string(manifest).expect("a file"), "enabled = ");
        assert!(!folders.library().exists());
    }

    #[test]
    fn a_link_at_our_names_is_replaced_and_never_followed() {
        let (folders, package, root) = made("links");
        let elsewhere = root.join("elsewhere");
        fs::create_dir_all(&elsewhere).expect("folders");
        fs::write(elsewhere.join("precious"), "precious").expect("a file");
        fs::create_dir_all(root.join("mods")).expect("folders");
        symlink(&elsewhere, &folders.install).expect("a link");
        install(&folders, &package).expect("installed");
        assert!(!folders.install.is_symlink());
        assert_eq!(fs::read_dir(&elsewhere).expect("a folder").count(), 1);

        for name in [folders.client.library(), HELPER, MOD_FILE] {
            let path = folders.install.join(name);
            fs::remove_file(&path).expect("gone");
            symlink(elsewhere.join("precious"), &path).expect("a link");
        }
        install(&folders, &package).expect("installed");
        assert!(!folders.library().is_symlink());
        let kept = fs::read_to_string(elsewhere.join("precious")).expect("a file");
        assert_eq!(kept, "precious");

        fs::remove_dir_all(&folders.install).expect("gone");
        symlink(&elsewhere, &folders.install).expect("a link");
        uninstall(&folders).expect("the link goes");
        assert!(elsewhere.join("precious").is_file() && !folders.install.exists());
    }

    #[test]
    fn a_file_that_is_not_the_one_of_the_manifest_changes_nothing() {
        let (folders, package, _) = made("digest");
        install(&folders, &package).expect("installed");
        fs::write(&package.helper.path, "another").expect("a file");
        let mut newer = package.clone();
        fs::write(&newer.library.path, "a newer library").expect("a file");
        newer.library.sha256 = FileDigest::of(b"a newer library");
        let refused = install(&folders, &newer);
        assert!(
            matches!(refused, Err(Error::DigestMismatch { .. })),
            "{refused:?}"
        );
        assert_eq!(
            fs::read_to_string(folders.library()).expect("a file"),
            "a library"
        );
        assert_eq!(fs::read_dir(&folders.install).expect("a folder").count(), 3);
    }

    #[test]
    fn another_processor_is_told_before_anything() {
        assert!(require_processor("x86_64").is_ok());
        let refused = require_processor("aarch64");
        assert!(
            matches!(refused, Err(Error::WrongProcessor(_))),
            "{refused:?}"
        );
    }
}
