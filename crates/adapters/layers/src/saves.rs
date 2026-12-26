//! Copies of the saves of the game, and putting one back (launcher.md §9.5).
//!
//! Only the saves of this game: the layers run others too, each in a folder of its title id. A copy
//! is complete or not there, and no save goes that no copy holds. Links inside the folder of the
//! saves are not followed. Never call any of it while the game runs.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::digest::FileDigest;
use crate::error::{Error, Result};
use crate::install::failed;
use crate::layer::{LayerId, LayerProfile, SavesSpec};
use crate::locate::Environment;
use crate::start::Start;
use crate::{own, proton};

/// How many copies of one layer stay.
const KEPT: usize = 10;
/// What is in a copy: the files, and then what they are. A folder without the latter is no copy.
const FILES: &str = "saves";
const RECORD: &str = "copy.json";

/// Where the saves of the game are for one layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saves {
    /// The layer.
    pub layer: LayerId,
    /// The title id of the game.
    pub title: u32,
    /// The folder, which need not be there yet.
    pub folder: PathBuf,
}

/// What a copy says of itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The layer it was taken for.
    pub layer: LayerId,
    /// The folder it came from.
    pub folder: PathBuf,
    /// The title id of the game.
    pub title: u32,
    /// When, in seconds since 1970.
    pub made: i64,
    /// Of all the files and their names.
    digest: String,
}

/// A copy that is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copied {
    /// The name of its folder.
    pub name: String,
    /// What it holds.
    pub record: Record,
}

impl Copied {
    /// The day and the minute it was made.
    pub fn when(&self) -> String {
        let made = OffsetDateTime::from_unix_timestamp(self.record.made);
        made.map_or_else(
            |_| self.name.clone(),
            |it| format!("{} {:02}:{:02} UTC", it.date(), it.hour(), it.minute()),
        )
    }
}

/// The saves that a start of the game at `game_exe` with the layer at `root` will use. `None` when
/// nobody has read where this layer keeps them. It may run the start script of the layer, so never
/// call it on the thread of the window.
pub fn find(
    profile: &LayerProfile,
    root: &Path,
    game_exe: &Path,
    env: &Environment,
) -> Result<Option<Saves>> {
    let Some(spec) = &profile.saves else {
        return Ok(None);
    };
    let data = match spec {
        SavesSpec::PengvinConfig => own::pengvin_saves(root, env)?,
        SavesSpec::Variable(name) if profile.start.script.is_some() => {
            proton::folder_of(profile, root, game_exe, env, name)?
        }
        // What the start hands to the layer, or what it leaves to the player's own.
        SavesSpec::Variable(name) => {
            let start = Start::new(profile, root, game_exe, env)?;
            let handed = start.env.into_iter().find(|(it, _)| it == name);
            let own = env.variables.get(name).filter(|it| !it.is_empty());
            let folder = handed
                .map(|(_, folder)| folder)
                .or_else(|| own.map(OsString::from))
                .ok_or_else(|| Error::LayerNotSetUp(format!("nothing says what {name} is")))?;
            root.join(folder)
        }
    };
    let title = title_id(game_exe)?;
    Ok(Some(Saves {
        layer: profile.id,
        title,
        folder: data.join(format!("{title:08X}")).join(FILES),
    }))
}

/// `Game/TitleId` of the `MicrosoftGame.config` beside the game, which the layers name its folder
/// after.
fn title_id(game_exe: &Path) -> Result<u32> {
    let game = game_exe.parent().unwrap_or(game_exe);
    let none = || Error::NoTitleId(game.to_owned());
    let is_it = |name: &OsString| name.eq_ignore_ascii_case("MicrosoftGame.config");
    let entries = fs::read_dir(game).map_err(|_| none())?;
    let file = entries.flatten().find(|it| is_it(&it.file_name()));
    let text = fs::read_to_string(file.ok_or_else(none)?.path()).map_err(|_| none())?;
    let (_, after) = text.split_once("<TitleId>").ok_or_else(none)?;
    let (id, _) = after.split_once('<').ok_or_else(none)?;
    u32::from_str_radix(id.trim(), 16).map_err(|_| none())
}

/// The copies of `layer` in `store`, the newest first.
pub fn copies(store: &Path, layer: LayerId) -> Vec<Copied> {
    let entries = fs::read_dir(store.join(layer.as_str()));
    let mut copies: Vec<(u128, Copied)> = entries
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let number = name.parse().ok()?;
            let text = fs::read_to_string(entry.path().join(RECORD)).ok()?;
            let record = serde_json::from_str(&text).ok()?;
            Some((number, Copied { name, record }))
        })
        .collect();
    copies.sort_by_key(|(number, _)| std::cmp::Reverse(*number));
    copies.into_iter().map(|(_, copy)| copy).collect()
}

/// Copies the saves into `store`. `None` when there are none, or the newest copy of them has all
/// that is there.
pub fn copy(saves: &Saves, store: &Path, now: SystemTime) -> Result<Option<Copied>> {
    make(saves, store, now, "", &|| {})
}

/// The copy `spare` stays, however old it is. `meanwhile` is for the tests: what happens to the
/// saves while they are copied.
fn make(
    saves: &Saves,
    store: &Path,
    now: SystemTime,
    spare: &str,
    meanwhile: &dyn Fn(),
) -> Result<Option<Copied>> {
    let kept = store.join(saves.layer.as_str());
    recover(&saves.folder)?;
    let Some(folder) = real(&saves.folder)? else {
        return Ok(None);
    };
    let at = |source| failed(&saves.folder, source);
    // Once more, for one that was busy just now.
    let (tree, digest) = snapshot(&folder)
        .or_else(|_| snapshot(&folder))
        .map_err(at)?;
    if tree.files.is_empty() {
        return Ok(None);
    }
    let all = copies(store, saves.layer);
    let is_of_these =
        |it: &&Copied| (&it.record.folder, it.record.title) == (&saves.folder, saves.title);
    if (all.iter().find(is_of_these)).is_some_and(|it| it.record.digest == digest) {
        return Ok(None);
    }

    let since = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let mut number = since.as_millis();
    while kept.join(number.to_string()).exists() {
        number += 1;
    }
    let name = number.to_string();
    let part = kept.join(format!("{name}.part"));
    let digest = attempt(&folder, &part, meanwhile)
        .or_else(|_| attempt(&folder, &part, meanwhile))
        .inspect_err(|_| {
            // The error at hand says more than one about the rest.
            let _ = fs::remove_dir_all(&part);
        })?;
    let record = Record {
        layer: saves.layer,
        folder: saves.folder.clone(),
        title: saves.title,
        made: i64::try_from(since.as_secs()).unwrap_or_default(),
        digest,
    };
    let written = |source| failed(&part, source);
    // A path that is no text cannot be written down, and then there is no copy.
    let text = serde_json::to_string(&record).map_err(|error| written(error.into()))?;
    let mut file = File::create_new(part.join(RECORD)).map_err(written)?;
    file.write_all(text.as_bytes()).map_err(written)?;
    file.sync_all().map_err(written)?;
    drop(file);
    fs::rename(&part, kept.join(&name)).map_err(written)?;

    let old = copies(store, saves.layer).into_iter().skip(KEPT);
    for old in old.filter(|it| it.name != spare) {
        // Renamed first, so that half of one never looks like a copy.
        let trash = kept.join(format!("{}.part", old.name));
        if fs::rename(kept.join(&old.name), &trash).is_ok() {
            let _ = fs::remove_dir_all(&trash);
        }
    }
    // What a launcher that was ended left.
    for entry in fs::read_dir(&kept).into_iter().flatten().flatten() {
        if entry.path().extension().is_some_and(|it| it == "part") {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
    Ok(Some(Copied { name, record }))
}

/// Copies `folder` to `part`, and returns the digest of both if they are the same after it.
fn attempt(folder: &Path, part: &Path, meanwhile: &dyn Fn()) -> Result<String> {
    let at = |source| failed(folder, source);
    clear(part)?;
    let tree = tree(folder).map_err(at)?;
    let files = part.join(FILES);
    copy_tree(folder, &tree, &files).map_err(at)?;
    meanwhile();
    let (_, copied) = snapshot(&files).map_err(at)?;
    let (_, there) = snapshot(folder).map_err(at)?;
    if copied != there {
        return Err(Error::SavesChanged(folder.to_owned()));
    }
    Ok(copied)
}

/// Puts `copied` into the folder it came from, after a copy of what is there now.
pub fn put_back(store: &Path, copied: &Copied, now: SystemTime) -> Result<()> {
    let record = &copied.record;
    let present = Saves {
        layer: record.layer,
        title: record.title,
        folder: record.folder.clone(),
    };
    recover(&present.folder)?;
    let target = real(&present.folder)?.unwrap_or_else(|| present.folder.clone());
    let at = |source| failed(&present.folder, source);
    let is_there = target.exists();
    if is_there && tree(&target).map_err(at)?.has_link {
        return Err(Error::SavesLink(target));
    }
    make(&present, store, now, &copied.name, &|| {})?;

    let source = store
        .join(record.layer.as_str())
        .join(&copied.name)
        .join(FILES);
    let (tree, digest) = snapshot(&source).map_err(|error| failed(&source, error))?;
    if digest != record.digest {
        let changed = io::Error::new(io::ErrorKind::InvalidData, "this copy has changed");
        return Err(failed(&source, changed));
    }
    // Beside the folder, so that it takes its place in one step.
    let staged = beside(&target, "sixm-new");
    let old = beside(&target, "sixm-old");
    clear(&staged)?;
    clear(&old)?;
    copy_tree(&source, &tree, &staged).map_err(at)?;
    if is_there {
        fs::rename(&target, &old).map_err(at)?;
    }
    if let Err(error) = fs::rename(&staged, &target) {
        if is_there {
            fs::rename(&old, &target).map_err(at)?;
        }
        return Err(at(error));
    }
    // A copy holds all of it.
    let _ = fs::remove_dir_all(&old);
    Ok(())
}

/// After a launcher that was ended between the two steps of [`put_back`]: the saves that were there
/// are beside their folder.
fn recover(folder: &Path) -> Result<()> {
    let old = beside(folder, "sixm-old");
    let is_gone =
        fs::symlink_metadata(folder).is_err_and(|it| it.kind() == io::ErrorKind::NotFound);
    if is_gone && old.is_dir() {
        fs::rename(&old, folder).map_err(|source| failed(folder, source))?;
    }
    Ok(())
}

fn beside(folder: &Path, end: &str) -> PathBuf {
    let mut name = folder.file_name().unwrap_or_default().to_owned();
    name.push(".");
    name.push(end);
    folder.with_file_name(name)
}

/// Where the folder of the saves really is: the player may have moved it and left a link. `None`
/// when there is none.
fn real(folder: &Path) -> Result<Option<PathBuf>> {
    match fs::canonicalize(folder) {
        Ok(it) => Ok(Some(it)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(failed(folder, source)),
    }
}

/// What a folder holds, by the paths below it, in order.
#[derive(Default)]
struct Tree {
    folders: Vec<PathBuf>,
    files: Vec<PathBuf>,
    /// One or more, which are not followed and not copied.
    has_link: bool,
}

fn tree(folder: &Path) -> io::Result<Tree> {
    let mut found = Tree::default();
    let mut waiting = vec![PathBuf::new()];
    while let Some(below) = waiting.pop() {
        for entry in fs::read_dir(folder.join(&below))? {
            let entry = entry?;
            let path = below.join(entry.file_name());
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                found.has_link = true;
            } else if kind.is_dir() {
                waiting.push(path.clone());
                found.folders.push(path);
            } else if kind.is_file() {
                found.files.push(path);
            }
        }
    }
    found.folders.sort();
    found.files.sort();
    Ok(found)
}

/// The tree of a folder, and the digest of its names and of what is in the files.
fn snapshot(folder: &Path) -> io::Result<(Tree, String)> {
    let tree = tree(folder)?;
    let mut list = String::new();
    for below in &tree.folders {
        let _ = writeln!(list, "{below:?}/");
    }
    for file in &tree.files {
        let digest = FileDigest::of_reader(&mut File::open(folder.join(file))?)?;
        let _ = writeln!(list, "{file:?} {digest}");
    }
    let digest = FileDigest::of_reader(&mut list.as_bytes())?;
    Ok((tree, digest.to_string()))
}

/// Writes what `tree` names into `to`, which is not there yet.
fn copy_tree(from: &Path, tree: &Tree, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for below in &tree.folders {
        fs::create_dir(to.join(below))?;
    }
    for file in &tree.files {
        let mut copy = File::create_new(to.join(file))?;
        io::copy(&mut File::open(from.join(file))?, &mut copy)?;
        copy.sync_all()?;
    }
    Ok(())
}

fn clear(folder: &Path) -> Result<()> {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(failed(folder, error)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
