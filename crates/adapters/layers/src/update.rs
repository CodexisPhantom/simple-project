//! Gets what a channel offers: the manifest, the decision what is old, and the files (launcher.md
//! §7.3).
//!
//! Nothing here opens a connection. An [`UpdateSource`] does, and it is not trusted: what it sends is
//! only as good as the signature of the manifest and the digests in it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use semver::Version;

use crate::channel::Channel;
use crate::digest::FileDigest;
use crate::error::{Error, Result};
use crate::install::{expect, failed, prepare};
use crate::layer::ClientFiles;
use crate::manifest::{
    Accepted, Artifact, ClientFile, Manifest, PlatformFile, Request, TrustAnchor, verify,
};
use crate::revocation::Revocations;

const MANIFEST: &str = "manifest.toml";
const SIGNATURE: &str = "manifest.toml.sig";
const REVOKED: &str = "revoked.sig";
/// Far more than a manifest needs. What is longer is cut, and then its signature does not fit.
const LONGEST_MANIFEST: u64 = 64 * 1024;
const CHUNK: usize = 64 * 1024;

/// A file on its way.
pub struct Body {
    /// How long it is, if the server says so.
    pub length: Option<u64>,
    /// Its bytes.
    pub reader: Box<dyn Read>,
}

/// Where the files of a channel are.
pub trait UpdateSource {
    /// Asks for the file `name` of `channel`. It gives up after a while, here and in every read.
    /// Only a server that says it has no such file is [`io::ErrorKind::NotFound`].
    fn open(&self, channel: Channel, name: &str) -> io::Result<Body>;
}

/// A file that the manifest names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Remote<'a> {
    /// Its name beside the manifest.
    pub file: &'a str,
    /// What it must hash to.
    pub sha256: FileDigest,
    /// Its length in bytes.
    pub size: u64,
}

impl<'a> From<&'a Artifact> for Remote<'a> {
    fn from(it: &'a Artifact) -> Self {
        Self {
            file: &it.file,
            sha256: it.sha256,
            size: it.size,
        }
    }
}

impl<'a> From<&'a ClientFile> for Remote<'a> {
    fn from(it: &'a ClientFile) -> Self {
        Self {
            file: &it.file,
            sha256: it.sha256,
            size: it.size,
        }
    }
}

impl<'a> From<&'a PlatformFile> for Remote<'a> {
    fn from(it: &'a PlatformFile) -> Self {
        Self {
            file: &it.file,
            sha256: it.sha256,
            size: it.size,
        }
    }
}

/// Something that is older than what the channel offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The launcher itself. Until this is done it can install nothing else of the manifest.
    Launcher,
    /// The client DLL.
    Client,
    /// The browser for the pages of resources.
    Cef,
}

/// What is on this computer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Present {
    /// Which client files the layer takes.
    pub files: ClientFiles,
    /// The digest of the client DLL in the mods folder.
    pub client: Option<FileDigest>,
    /// The browser bundle, if it is whole.
    pub cef: Option<Version>,
    /// Somebody needs the bundle. It is large, and most sessions never open a page.
    pub needs_cef: bool,
}

/// Gets the manifest of a channel, and refuses one that is not trusted.
///
/// The file `revoked` remembers the release keys that were ever taken back, whatever becomes of the
/// manifest: a server that has the leaked key can also leave the list out.
pub fn fetch_manifest(
    source: &dyn UpdateSource,
    anchors: &[TrustAnchor],
    revoked: &Path,
    request: &Request<'_>,
) -> Result<(Manifest, Accepted)> {
    let read = |file: &str| {
        twice(|| {
            let lost = |source| lost(file, source);
            let body = source.open(request.channel, file).map_err(lost)?;
            let mut bytes = Vec::new();
            let mut reader = body.reader.take(LONGEST_MANIFEST);
            reader.read_to_end(&mut bytes).map_err(lost)?;
            Ok(bytes)
        })
    };
    let mut keys = remembered(revoked).map_err(|source| failed(revoked, source))?;
    match read(REVOKED) {
        Ok(list) => {
            let mut new = Revocations::verify(&list, anchors, request.own)?.keys;
            new.retain(|key| !keys.contains(key));
            remember(revoked, &new).map_err(|source| failed(revoked, source))?;
            keys.append(&mut new);
        }
        // No key was ever taken back.
        Err(Error::Source { source, .. }) if source.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let bytes = read(MANIFEST)?;
    let signature = read(SIGNATURE)?;
    let manifest = verify(&bytes, &signature, anchors, &keys, request)?;
    let accepted = Accepted {
        sequence: manifest.sequence,
        sha256: FileDigest::of(&bytes),
    };
    tracing::info!(sequence = accepted.sequence, sha256 = %accepted.sha256, "manifest accepted");
    Ok((manifest, accepted))
}

/// The keys in the file at `path`, one in each line.
fn remembered(path: &Path) -> io::Result<Vec<[u8; 32]>> {
    let text = match fs::read(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        text => text?,
    };
    let lines = text.split(|&it| it == b'\n').filter(|it| !it.is_empty());
    let key = |line| STANDARD.decode(line).ok()?.try_into().ok();
    // A line that broke off comes again with the next list.
    Ok(lines.filter_map(key).collect())
}

/// Only adds to the file, so that two updates at the same time lose nothing.
fn remember(path: &Path, keys: &[[u8; 32]]) -> io::Result<()> {
    if keys.is_empty() {
        return Ok(());
    }
    // The first line end is for a line that broke off.
    let lines = keys
        .iter()
        .map(|key| format!("\n{}\n", STANDARD.encode(key)));
    let lines: String = lines.collect();
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut file = OpenOptions::new().append(true).create(true).open(path)?;
    file.write_all(lines.as_bytes())?;
    file.sync_all()?;
    tracing::warn!(keys = keys.len(), "release keys were revoked");
    Ok(())
}

/// What to renew, in this order. `own` is the version of the launcher.
pub fn plan_update(present: &Present, manifest: &Manifest, own: &Version) -> Vec<Step> {
    let mut steps = Vec::new();
    if *own < manifest.launcher.min_version {
        steps.push(Step::Launcher);
    }
    let offered = match present.files {
        ClientFiles::Dll => Some(manifest.client.sha256),
        ClientFiles::Pengvin => manifest.pengvin.as_ref().map(|it| it.library.sha256),
    };
    // A channel without a client for this layer has nothing to renew.
    if offered.is_some() && present.client != offered {
        steps.push(Step::Client);
    }
    if let Some(cef) = &manifest.cef
        && present.needs_cef
        && present.cef.as_ref() != Some(&cef.version)
    {
        steps.push(Step::Cef);
    }
    steps
}

/// Downloads a file into the folder `into`, which no other user may write to, and checks it. Whoever
/// uses it checks it again, because the folder is open to other programs of this user.
///
/// `progress` hears how many bytes are there, and stops the download with `false`.
pub fn download(
    source: &dyn UpdateSource,
    channel: Channel,
    remote: Remote<'_>,
    into: &Path,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<PathBuf> {
    fs::create_dir_all(into).map_err(|source| failed(into, source))?;
    prepare(into)?;
    // No program loads or runs a file with this ending.
    let path = into.join(format!("{}.part", remote.file));
    let result = twice(|| {
        let body = source.open(channel, remote.file);
        let body = body.map_err(|source| lost(remote.file, source))?;
        if let Some(found) = body.length {
            expect_length(remote, found)?;
        }
        receive(body.reader, remote, &path, progress)
    });
    if let Err(error) = result {
        // The error at hand says more than one about the rest of the file.
        let _ = fs::remove_file(&path);
        return Err(error);
    }
    tracing::info!(file = remote.file, bytes = remote.size, "downloaded");
    Ok(path)
}

fn receive(
    reader: Box<dyn Read>,
    remote: Remote<'_>,
    path: &Path,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<()> {
    let written = |source| failed(path, source);
    let mut file = create(path).map_err(written)?;
    // One more, to see that there is more.
    let mut reader = reader.take(remote.size.saturating_add(1));
    let mut chunk = vec![0; CHUNK];
    let mut found = 0;
    loop {
        let length = match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(length) => length,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(lost(remote.file, error)),
        };
        file.write_all(&chunk[..length]).map_err(written)?;
        found += length as u64;
        if !progress(found) {
            return Err(Error::Cancelled);
        }
    }
    expect_length(remote, found)?;
    file.sync_all().map_err(written)?;
    file.rewind().map_err(written)?;
    let digest = FileDigest::of_reader(&mut file).map_err(written)?;
    expect(path, remote.sha256, digest)
}

/// A new file. What an earlier try left goes first, and of a link only the link does.
fn create(path: &Path) -> io::Result<File> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true).open(path)
}

fn expect_length(remote: Remote<'_>, found: u64) -> Result<()> {
    if found == remote.size {
        return Ok(());
    }
    Err(Error::Length {
        file: remote.file.to_owned(),
        expected: remote.size,
        found,
    })
}

/// Tries again once when the way was the problem. A file that is wrong stays wrong, and one that is
/// not there does not come.
fn twice<T>(mut act: impl FnMut() -> Result<T>) -> Result<T> {
    let may_help = |error: &Error| match error {
        Error::Source { source, .. } => source.kind() != io::ErrorKind::NotFound,
        Error::Length { .. } => true,
        _ => false,
    };
    match act() {
        Err(error) if may_help(&error) => {
            tracing::warn!(%error, "trying again");
            act()
        }
        result => result,
    }
}

fn lost(file: &str, source: io::Error) -> Error {
    Error::Source {
        file: file.to_owned(),
        source,
    }
}
