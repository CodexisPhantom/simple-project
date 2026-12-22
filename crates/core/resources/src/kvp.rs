//! What resources keep across restarts: a text for each key, in a folder of their own
//! (scripting.md §10.7).
//!
//! A key has a file whose name is the hash of the key, so no key can name a path. The file is
//! written next to its place and renamed over it: a server that dies leaves the old value or the
//! new one. Nothing waits for the disk, so a power cut may lose what was written a moment before;
//! the checksum in the file tells when it left half of one.
//!
//! The files are written on a thread of their own ([`writer`]): making one takes longer than a
//! script may run in a tick.

mod writer;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::{fs, io};

use sixm_telemetry::Clock;
use thiserror::Error;

use crate::ResourceName;
use crate::package::digest::{Digest, hex_encode, sha256};
use writer::{Job, Writer};

/// Longest key, in bytes.
pub const MAX_KEY_BYTES: usize = 128;
/// Longest value, in bytes.
pub const MAX_VALUE_BYTES: usize = 64 * 1024;
/// The checksum and the length of the key, before the key and its value.
const HEADER_BYTES: usize = 32 + 2;

/// How much there is room for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KvpLimits {
    /// Keys of one resource.
    pub keys: usize,
    /// Bytes of the keys and values of one resource.
    pub resource_bytes: u64,
    /// The same of all resources of the server.
    pub server_bytes: u64,
    /// How often one resource writes or deletes in a second.
    pub writes_per_s: u32,
}

impl Default for KvpLimits {
    fn default() -> Self {
        Self {
            keys: 1024,
            resource_bytes: 16 * 1024 * 1024,
            server_bytes: 256 * 1024 * 1024,
            writes_per_s: 60,
        }
    }
}

/// Why a key is not read or written.
#[derive(Debug, Error)]
pub enum KvpError {
    /// The key is too long.
    #[error("a key has at most {MAX_KEY_BYTES} bytes, not {0}")]
    LongKey(usize),
    /// The value is too long.
    #[error("a value has at most {MAX_VALUE_BYTES} bytes, not {0}")]
    LongValue(usize),
    /// The resource has no room for another key.
    #[error("a resource keeps at most {0} keys")]
    TooManyKeys(usize),
    /// The resource has no room for the value.
    #[error("a resource keeps at most {0} bytes")]
    ResourceFull(u64),
    /// The server has no room for the value.
    #[error("all resources of the server together keep at most {0} bytes")]
    ServerFull(u64),
    /// The resource writes in a loop.
    #[error("a resource writes at most {0} times per second")]
    TooFast(u32),
    /// The file of the key is not what was written. Writing the key replaces it.
    #[error("the value was damaged on the disk, in {0}")]
    Damaged(PathBuf),
    /// The disk refuses.
    #[error("{path}: {source}")]
    Io {
        /// The file or folder.
        path: PathBuf,
        /// What it said.
        source: io::Error,
    },
    /// An earlier write of the resource is not on the disk, and would be gone after a restart.
    #[error("an earlier value was not stored: {0}")]
    Lost(Box<KvpError>),
}

struct Kept {
    /// Of the key and the value.
    bytes: u64,
    /// `None` until somebody asks.
    value: Option<String>,
}

/// What one resource keeps.
#[derive(Default)]
struct Shelf {
    /// By the hash of the key.
    keys: HashMap<Digest, Kept>,
    bytes: u64,
    /// The second of the last writes, and how many it has.
    second: i64,
    writes: u32,
}

/// The values of all resources. A resource is known by its name, so an update keeps its values.
pub struct KvpStore {
    root: PathBuf,
    limits: KvpLimits,
    clock: Arc<dyn Clock>,
    shelves: HashMap<ResourceName, Shelf>,
    bytes: u64,
    writer: Writer,
}

fn at(path: &Path) -> impl Fn(io::Error) -> KvpError + '_ {
    |source| KvpError::Io {
        path: path.to_owned(),
        source,
    }
}

impl KvpStore {
    /// Looks at what is in the folder `root`, which does not have to exist. The values are read
    /// when somebody asks for them.
    pub fn open(
        root: impl Into<PathBuf>,
        limits: KvpLimits,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, KvpError> {
        let root = root.into();
        let mut shelves = HashMap::new();
        for (path, name) in children(&root)? {
            let Ok(resource) = ResourceName::parse(&name) else {
                continue;
            };
            shelves.insert(resource, Shelf::found(&path)?);
        }
        Ok(Self {
            bytes: shelves.values().map(|shelf| shelf.bytes).sum(),
            root,
            limits,
            clock,
            shelves,
            writer: Writer::default(),
        })
    }

    fn file(&self, resource: &ResourceName, key: &Digest) -> PathBuf {
        self.root.join(resource.as_str()).join(hex_encode(key))
    }

    /// The value of a key of `resource`, if it has one.
    pub fn get(&mut self, resource: &ResourceName, key: &str) -> Result<Option<String>, KvpError> {
        let hash = hashed(key)?;
        let file = self.file(resource, &hash);
        let shelf = self.shelves.get_mut(resource);
        let Some(kept) = shelf.and_then(|shelf| shelf.keys.get_mut(&hash)) else {
            return Ok(None);
        };
        if kept.value.is_none() {
            let bytes = fs::read(&file).map_err(at(&file))?;
            let value = unpacked(&bytes, key).ok_or(KvpError::Damaged(file))?;
            kept.value = Some(value.to_owned());
        }
        Ok(kept.value.clone())
    }

    /// Writes a key of `resource`. It is on its way to the disk when this returns. An error may be
    /// about an earlier write, which the disk refused since. Nothing is written then.
    pub fn set(&mut self, resource: &ResourceName, key: &str, value: &str) -> Result<(), KvpError> {
        let hash = hashed(key)?;
        if value.len() > MAX_VALUE_BYTES {
            return Err(KvpError::LongValue(value.len()));
        }
        self.count_write(resource)?;
        let limits = self.limits;
        let shelf = self.shelves.entry(resource.clone()).or_default();
        let before = shelf.keys.get(&hash).map(|kept| kept.bytes);
        if before.is_none() && shelf.keys.len() >= limits.keys {
            return Err(KvpError::TooManyKeys(limits.keys));
        }
        let (before, bytes) = (before.unwrap_or(0), (key.len() + value.len()) as u64);
        if shelf.bytes - before + bytes > limits.resource_bytes {
            return Err(KvpError::ResourceFull(limits.resource_bytes));
        }
        if self.bytes - before + bytes > limits.server_bytes {
            return Err(KvpError::ServerFull(limits.server_bytes));
        }

        let file = self.root.join(resource.as_str()).join(hex_encode(&hash));
        let (key, value) = (key.to_owned(), value.to_owned());
        let job = Job::Write {
            file,
            key,
            value: value.clone(),
        };
        self.writer.send(resource, job)?;
        let value = Some(value);
        shelf.keys.insert(hash, Kept { bytes, value });
        shelf.bytes = shelf.bytes - before + bytes;
        self.bytes = self.bytes - before + bytes;
        Ok(())
    }

    /// Forgets a key of `resource`. One it does not have is no error.
    pub fn delete(&mut self, resource: &ResourceName, key: &str) -> Result<(), KvpError> {
        let hash = hashed(key)?;
        self.count_write(resource)?;
        let file = self.file(resource, &hash);
        let Some(shelf) = self.shelves.get_mut(resource) else {
            return Ok(());
        };
        if let Some(bytes) = shelf.keys.get(&hash).map(|kept| kept.bytes) {
            self.writer.send(resource, Job::Remove(file))?;
            shelf.keys.remove(&hash);
            shelf.bytes -= bytes;
            self.bytes -= bytes;
        }
        Ok(())
    }

    /// Waits until everything is on its way to the disk. A store that is dropped does so too.
    pub fn flush(&mut self) {
        self.writer.flush();
    }

    /// Forgets all that `resource` keeps. False when that was nothing. This waits for the disk.
    pub fn clear(&mut self, resource: &ResourceName) -> Result<bool, KvpError> {
        self.flush();
        let Some(shelf) = self.shelves.remove(resource) else {
            return Ok(false);
        };
        self.bytes -= shelf.bytes;
        let folder = self.root.join(resource.as_str());
        match fs::remove_dir_all(&folder) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(at(&folder)(error)),
            _ => Ok(!shelf.keys.is_empty()),
        }
    }

    fn count_write(&mut self, resource: &ResourceName) -> Result<(), KvpError> {
        if let Some(error) = self.writer.take_failure(resource) {
            return Err(KvpError::Lost(Box::new(error)));
        }
        let second = self.clock.monotonic_us().0.div_euclid(1_000_000);
        let shelf = self.shelves.entry(resource.clone()).or_default();
        if shelf.second != second {
            (shelf.second, shelf.writes) = (second, 0);
        }
        if shelf.writes >= self.limits.writes_per_s {
            return Err(KvpError::TooFast(self.limits.writes_per_s));
        }
        shelf.writes += 1;
        Ok(())
    }
}

impl Shelf {
    /// What is in the folder of a resource, without reading it. A file that a dying server did not
    /// finish is removed.
    fn found(folder: &Path) -> Result<Self, KvpError> {
        let mut shelf = Self::default();
        for (path, name) in children(folder)? {
            if name.ends_with(".tmp") {
                fs::remove_file(&path).map_err(at(&path))?;
                continue;
            }
            let Some(hash) = from_hex(&name) else {
                continue;
            };
            let bytes = fs::metadata(&path).map_err(at(&path))?.len();
            let bytes = bytes.saturating_sub(HEADER_BYTES as u64);
            shelf.bytes += bytes;
            shelf.keys.insert(hash, Kept { bytes, value: None });
        }
        Ok(shelf)
    }
}

/// The path and the name of all that is in `folder`, which may be missing.
fn children(folder: &Path) -> Result<Vec<(PathBuf, String)>, KvpError> {
    let entries = match fs::read_dir(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.map_err(at(folder))?,
    };
    let child = |entry: io::Result<fs::DirEntry>| {
        let entry = entry.map_err(at(folder))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        Ok((entry.path(), name))
    };
    entries.map(child).collect()
}

fn hashed(key: &str) -> Result<Digest, KvpError> {
    if key.len() > MAX_KEY_BYTES {
        return Err(KvpError::LongKey(key.len()));
    }
    Ok(sha256(key.as_bytes()))
}

fn from_hex(name: &str) -> Option<Digest> {
    if name.len() != 64 || !name.bytes().all(|it| it.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |at: usize| u8::from_str_radix(&name[2 * at..2 * at + 2], 16);
    let mut digest = Digest::default();
    for (at, digit) in digest.iter_mut().enumerate() {
        *digit = byte(at).ok()?;
    }
    Some(digest)
}

/// The key and its value as they are in the file.
fn packed(key: &str, value: &str) -> Vec<u8> {
    let mut bytes = vec![0; 32];
    bytes.extend((key.len() as u16).to_le_bytes());
    bytes.extend(key.as_bytes());
    bytes.extend(value.as_bytes());
    let checksum = sha256(&bytes[32..]);
    bytes[..32].copy_from_slice(&checksum);
    bytes
}

/// The value in the file of `key`. `None` when it is not what was written.
fn unpacked<'a>(bytes: &'a [u8], key: &str) -> Option<&'a str> {
    let (checksum, rest) = bytes.split_first_chunk::<32>()?;
    if sha256(rest) != *checksum {
        return None;
    }
    let (len, rest) = rest.split_first_chunk::<2>()?;
    let (found, value) = rest.split_at_checked(u16::from_le_bytes(*len).into())?;
    if found != key.as_bytes() {
        return None;
    }
    std::str::from_utf8(value).ok()
}
