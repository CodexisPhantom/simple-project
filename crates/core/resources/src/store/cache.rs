//! The packages a client keeps from one join to the next (scripting.md §4.6).
//!
//! ```text
//! cache/packages/<digest>/...                      whole packages, all of whose files were checked
//! cache/staging/<digest>.<session>/package/...     checked files of a package that is not whole
//! cache/staging/<digest>.<session>/partial/<n>     files that are not whole
//! cache/index.toml                                 what is in `packages`, and when it was last used
//! cache/last_error.json                            why a package of this session does not run
//! ```
//!
//! The package digest names every folder, so two servers with the same package share one copy, and
//! what a dropped connection left is never taken for part of another package.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sixm_telemetry::Clock;

use crate::config::Config;
use crate::error::{Error, Result};
use crate::manifest::table::{optional_array_tables, required_string};
use crate::package::digest::{self, Digest, Entry, hex_encode};
use crate::package::{PackageRoot, ResourcePackage, loader};
use crate::signature::parse_digest;
use crate::transfer::{Advert, Failure};

/// How long the parts of a package wait for the player to come back: a day.
const STAGED_MS: i64 = 24 * 60 * 60 * 1000;

/// The cache of a client. One session uses it at a time.
pub struct Cache {
    config: Config,
    clock: Arc<dyn Clock>,
    /// What is in `packages`.
    index: BTreeMap<Digest, Cached>,
    /// The packages of the server the player is on, which stay.
    in_use: BTreeSet<Digest>,
    session: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Cached {
    name: String,
    size: u64,
    last_used_ms: i64,
}

/// What there is of a package.
#[derive(Debug)]
pub(crate) enum Prepared {
    /// All of it, and every file is the one that was advertised.
    Whole(Box<ResourcePackage>),
    /// These files are missing: their place in the advert, and the bytes there are of each.
    Missing(Vec<(usize, u64)>),
}

impl Cache {
    /// Opens the cache of `config`. What the index does not know, or knows and is not there, goes.
    pub fn open(config: &Config, clock: Arc<dyn Clock>) -> Result<Self> {
        let mut cache = Self {
            config: config.clone(),
            clock,
            index: BTreeMap::new(),
            in_use: BTreeSet::new(),
            session: 0,
        };
        fs::create_dir_all(&config.cache_root)?;
        fs::create_dir_all(cache.beside("staging"))?;
        // It is only a cache: one that cannot be read starts over.
        let index = fs::read_to_string(cache.beside("index.toml")).unwrap_or_default();
        let index = read_index(&index).unwrap_or_else(|error| {
            tracing::warn!(%error, "the package cache starts over");
            BTreeMap::new()
        });
        for (digest, folder) in folders(&config.cache_root)? {
            match index.get(&digest) {
                Some(cached) => drop(cache.index.insert(digest, cached.clone())),
                None => fs::remove_dir_all(folder)?,
            }
        }
        cache.remove_old_parts()?;
        cache.sweep()?;
        Ok(cache)
    }

    /// Starts over for the server of `session`.
    pub(crate) fn begin(&mut self, session: u32) {
        self.session = session;
        self.in_use.clear();
        let _ = fs::remove_file(self.beside("last_error.json"));
    }

    /// Finds out what there is of a package. Every file is hashed again, since anything on this
    /// machine may have written to it.
    pub(crate) fn prepare(&mut self, advert: &Advert) -> Result<Prepared> {
        self.in_use.insert(advert.digest);
        if self.index.contains_key(&advert.digest) {
            let folder = self.folder(&advert.digest);
            match loader::load_client(&folder, advert) {
                Ok(package) => {
                    self.used(advert)?;
                    return Ok(Prepared::Whole(Box::new(package)));
                }
                Err(error) => {
                    tracing::warn!(resource = %advert.name, %error, "a cached package was changed");
                    self.forget(&advert.digest)?;
                }
            }
        }
        let staging = self.take_over(&advert.digest)?;
        let mut missing = Vec::new();
        for (index, entry) in advert.files.iter().enumerate() {
            if digest::read_again(&staging.join("package"), entry).is_err() {
                let partial = partial(&staging, index);
                let have = fs::metadata(&partial).map_or(0, |it| it.len());
                if have > entry.size {
                    fs::remove_file(&partial)?;
                    missing.push((index, 0));
                } else {
                    missing.push((index, have));
                }
            }
        }
        if missing.is_empty() {
            return self.promote(advert).map(Box::new).map(Prepared::Whole);
        }
        Ok(Prepared::Missing(missing))
    }

    /// Where a missing file goes.
    pub(crate) fn part(&self, advert: &Advert, file: usize) -> Part {
        let staging = self.staging(&advert.digest);
        let entry = advert.files[file].clone();
        Part {
            partial: partial(&staging, file),
            whole: staging.join("package").join(entry.path.as_str()),
            entry,
        }
    }

    /// Makes a package whose files are all there one that can run. Nobody sees it half done: its
    /// folder moves at once.
    pub(crate) fn promote(&mut self, advert: &Advert) -> Result<ResourcePackage> {
        let staging = self.staging(&advert.digest);
        let mut package = loader::load_client(&staging.join("package"), advert)?;
        let folder = self.folder(&advert.digest);
        remove(&folder)?;
        fs::rename(staging.join("package"), &folder)?;
        remove(&staging)?;
        self.used(advert)?;
        self.sweep()?;
        package.root = PackageRoot::from_canonical(fs::canonicalize(&folder)?);
        Ok(package)
    }

    /// Drops the parts of a package. One that is whole stays: another server may have it too.
    pub(crate) fn discard(&mut self, digest: &Digest) -> Result<()> {
        Ok(remove(&self.staging(digest))?)
    }

    /// Writes down why a package does not run, where the launcher finds it (launcher.md §8).
    pub(crate) fn note(&self, failure: &Failure) -> Result<()> {
        let record = serde_json::json!({
            "code": failure.reason.code(),
            "message": failure.to_string(),
            "resource": failure.resource,
        });
        let text = format!("{record}\n");
        Ok(replace(&self.beside("last_error.json"), &text)?)
    }

    /// The packages in it, by digest.
    pub fn packages(&self) -> impl Iterator<Item = &Digest> {
        self.index.keys()
    }

    fn used(&mut self, advert: &Advert) -> Result<()> {
        let cached = Cached {
            name: advert.name.to_string(),
            size: advert.size(),
            last_used_ms: self.clock.unix_ms(),
        };
        self.index.insert(advert.digest, cached);
        self.write_index()
    }

    fn forget(&mut self, digest: &Digest) -> Result<()> {
        if self.index.remove(digest).is_some() {
            // In this order: a folder nobody knows goes at the next start.
            self.write_index()?;
            remove(&self.folder(digest))?;
        }
        Ok(())
    }

    /// Removes whole packages, the one not used for longest first, until the rest fits.
    fn sweep(&mut self) -> Result<()> {
        loop {
            let sizes = self.index.values().map(|it| it.size);
            if sizes.fold(0, u64::saturating_add) <= self.config.max_cache_bytes {
                return Ok(());
            }
            let old = self.index.iter();
            let old = old.filter(|(digest, _)| !self.in_use.contains(*digest));
            let Some(oldest) = old.min_by_key(|(_, it)| it.last_used_ms).map(|(it, _)| *it) else {
                return Ok(());
            };
            self.forget(&oldest)?;
        }
    }

    /// The folder for the parts of a package, with what an earlier session left.
    fn take_over(&self, digest: &Digest) -> Result<PathBuf> {
        let staging = self.staging(digest);
        for (_, folder) in folders(&self.beside("staging"))?
            .into_iter()
            .filter(|(of, folder)| of == digest && *folder != staging)
        {
            if staging.exists() {
                fs::remove_dir_all(folder)?;
            } else {
                fs::rename(folder, &staging)?;
            }
        }
        fs::create_dir_all(staging.join("package"))?;
        fs::create_dir_all(staging.join("partial"))?;
        Ok(staging)
    }

    fn remove_old_parts(&self) -> Result<()> {
        for (_, folder) in folders(&self.beside("staging"))? {
            let changed = fs::metadata(folder.join("partial")).and_then(|it| it.modified());
            let changed = changed.ok().and_then(|at| {
                let since = at.duration_since(std::time::UNIX_EPOCH).ok()?;
                i64::try_from(since.as_millis()).ok()
            });
            if changed.is_none_or(|at| self.clock.unix_ms().saturating_sub(at) > STAGED_MS) {
                fs::remove_dir_all(folder)?;
            }
        }
        Ok(())
    }

    fn write_index(&self) -> Result<()> {
        let mut text = String::new();
        for (digest, cached) in &self.index {
            let _ = write!(
                text,
                "[[package]]\ndigest = \"{}\"\nname = \"{}\"\nsize = {}\nlast_used_ms = {}\n\n",
                hex_encode(digest),
                cached.name,
                cached.size,
                cached.last_used_ms
            );
        }
        Ok(replace(&self.beside("index.toml"), &text)?)
    }

    fn folder(&self, digest: &Digest) -> PathBuf {
        self.config.cache_root.join(hex_encode(digest))
    }

    fn staging(&self, digest: &Digest) -> PathBuf {
        let name = format!("{}.{}", hex_encode(digest), self.session);
        self.beside("staging").join(name)
    }

    /// Something next to the folder of the packages.
    fn beside(&self, name: &str) -> PathBuf {
        self.config.cache_root.with_file_name(name)
    }
}

/// A file on its way into the cache.
#[derive(Debug)]
pub(crate) struct Part {
    partial: PathBuf,
    whole: PathBuf,
    entry: Entry,
}

impl Part {
    /// Opens what there is of it to go on after `from` bytes.
    pub(crate) fn open(&self, from: u64) -> io::Result<File> {
        use std::io::{Seek as _, SeekFrom};
        let mut options = File::options();
        let mut file = options
            .create(true)
            .truncate(false)
            .write(true)
            .open(&self.partial)?;
        file.set_len(from)?;
        file.seek(SeekFrom::End(0))?;
        Ok(file)
    }

    /// The bytes there are.
    pub(crate) fn have(&self) -> u64 {
        fs::metadata(&self.partial).map_or(0, |it| it.len())
    }

    /// Checks the whole file and puts it to the others. The error of a file that is not the
    /// advertised one is its hash, and nothing is left of it.
    pub(crate) fn finish(&self) -> io::Result<std::result::Result<(), Digest>> {
        let actual = digest::sha256(&fs::read(&self.partial)?);
        if actual != self.entry.sha256 {
            fs::remove_file(&self.partial)?;
            return Ok(Err(actual));
        }
        if let Some(folder) = self.whole.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::rename(&self.partial, &self.whole)?;
        Ok(Ok(()))
    }
}

/// The path in the package is not used: a file that was not checked has no say in what it is called.
fn partial(staging: &Path, index: usize) -> PathBuf {
    staging.join("partial").join(index.to_string())
}

/// The folders in `root` that are named after a digest.
fn folders(root: &Path) -> io::Result<Vec<(Digest, PathBuf)>> {
    let mut folders = Vec::new();
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        let name = path.file_name().and_then(|it| it.to_str());
        let digest = name.map(|name| name.split('.').next().unwrap_or_default());
        let digest = digest.and_then(|digest| parse_digest("digest", digest).ok());
        folders.extend(digest.map(|digest| (digest, path)));
    }
    Ok(folders)
}

fn remove(folder: &Path) -> io::Result<()> {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Writes a file that is always whole.
fn replace(path: &Path, text: &str) -> io::Result<()> {
    let next = path.with_extension("tmp");
    fs::write(&next, text)?;
    fs::rename(next, path)
}

fn read_index(text: &str) -> Result<BTreeMap<Digest, Cached>> {
    let table: toml::Table =
        text.parse()
            .map_err(|error: toml::de::Error| Error::ManifestSyntax {
                message: error.message().to_owned(),
            })?;
    let packages = optional_array_tables(&table, "package")?;
    let packages = packages.into_iter().map(|package| {
        let number = |key| package.get(key).and_then(toml::Value::as_integer);
        let cached = Cached {
            name: required_string(package, "name")?.to_owned(),
            size: number("size")
                .and_then(|size| u64::try_from(size).ok())
                .unwrap_or(u64::MAX),
            last_used_ms: number("last_used_ms").unwrap_or(0),
        };
        Ok((
            parse_digest("digest", required_string(package, "digest")?)?,
            cached,
        ))
    });
    packages.collect()
}
