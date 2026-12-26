//! The one error type of `sixm-layers`.

use std::path::PathBuf;
use std::time::Duration;

use thiserror::Error;
use uuid::Uuid;

use crate::digest::FileDigest;
use crate::manifest::ManifestError;
use crate::target::AddressError;

/// Errors returned by profile parsing, folder resolution, fingerprint scoring, and
/// by the settings, launch and status files.
#[derive(Debug, Error)]
pub enum Error {
    /// A profile file is not valid TOML or does not match the strict schema.
    #[error("invalid layer profile `{profile}`: {source}")]
    ProfileParse {
        /// Profile name (`larp`, `larp-amd`, `revictory` or `victory`).
        profile: String,
        /// The TOML parser error.
        #[source]
        source: toml::de::Error,
    },
    /// A profile parsed as TOML but failed a semantic check.
    #[error("invalid layer profile `{profile}`: {message}")]
    ProfileInvalid {
        /// Profile name.
        profile: String,
        /// What is wrong with the value.
        message: String,
    },
    /// A layer id string is not one of the four known profiles.
    #[error("unknown layer id `{0}`")]
    UnknownLayerId(String),
    /// A profile has no executable candidate.
    #[error("profile `{profile}` has no executable candidate at `{path}`")]
    ExecutableNotFound {
        /// Profile name.
        profile: &'static str,
        /// The candidate checked.
        path: PathBuf,
    },
    /// The injected environment has no per-user application data folder.
    #[error("profile `{profile}` needs `local_appdata`, but the injected environment has none")]
    MissingLocalAppData {
        /// Profile name.
        profile: &'static str,
    },
    /// A profile declares no install folder.
    #[error("profile `{profile}` has no install folder")]
    MissingInstallFolder {
        /// Profile name.
        profile: &'static str,
    },
    /// A mods folder of the layer cannot be read, so what it holds is not known.
    #[error("cannot read the mods folder `{path}`: {source}")]
    ModsFolder {
        /// The folder.
        path: PathBuf,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// A file of an install cannot be read, written or moved.
    #[error("`{path}`: {source}")]
    File {
        /// The file.
        path: PathBuf,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// The layer runs, and a DLL it has loaded cannot be replaced.
    #[error("close {exe} first (process {pid})")]
    LayerRuns {
        /// The name of its executable.
        exe: String,
        /// The process.
        pid: u32,
    },
    /// The Linux start of a layer needs umu-launcher, which is not installed.
    #[error("umu-run is not installed; the Linux start of the layer needs umu-launcher")]
    NoUmu,
    /// The script of the layer says that something is missing, or its Proton prefix is not made yet.
    #[error("the Linux setup of the layer is not complete:\n{0}")]
    LayerNotSetUp(String),
    /// A file that the player may have changed, of a mod package or of PengVIn, and that cannot be
    /// read.
    #[error("cannot read `{path}`, so it is left as it is: {reason}")]
    ModFile {
        /// The file.
        path: PathBuf,
        /// Why.
        reason: String,
    },
    /// Without it nobody can say which saves are the ones of this game.
    #[error("no MicrosoftGame.config with a title id in {0}")]
    NoTitleId(PathBuf),
    /// Something writes them right now.
    #[error("the saves in {0} changed while they were copied, twice")]
    SavesChanged(PathBuf),
    /// A copy holds no links, so putting it back would lose this one.
    #[error("{0} holds a link, so nothing was changed")]
    SavesLink(PathBuf),
    /// The client of this layer is not built for the processor.
    #[error("the client for PengVIn is for x86-64 processors, this computer has {0}")]
    WrongProcessor(String),
    /// The channel offers no client for this layer.
    #[error("this update channel has no client for the layer yet")]
    NoClientInChannel,
    /// Whether the layer runs is not known.
    #[error("cannot tell whether the layer runs: {0}")]
    Processes(#[source] std::io::Error),
    /// Other users of this machine can write to the folder, so they could replace the client.
    #[error("other users can write to `{0}`, so nothing is installed there")]
    SharedFolder(PathBuf),
    /// A file is not the one that the manifest names.
    #[error("`{path}` has the SHA-256 {found}, not {expected}")]
    DigestMismatch {
        /// The file.
        path: PathBuf,
        /// What it should be.
        expected: FileDigest,
        /// What it is.
        found: FileDigest,
    },
    /// The update server does not answer, or stops in the middle.
    #[error("cannot get `{file}`: {source}")]
    Source {
        /// The file.
        file: String,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// The update server has a file of another length.
    #[error("the server sends {found} bytes of `{file}`, the manifest says {expected}")]
    Length {
        /// The file.
        file: String,
        /// What it should be.
        expected: u64,
        /// What it is.
        found: u64,
    },
    /// The user does not want the download any more.
    #[error("the download was cancelled")]
    Cancelled,
    /// An update manifest is not trusted, or not for this launcher.
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    /// An archive cannot be read.
    #[error("`{path}` is not a whole archive: {source}")]
    Archive {
        /// The archive.
        path: PathBuf,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// An archive holds something that has no business in it, so nothing of it is used.
    #[error("the archive holds `{entry}`, {why}")]
    ArchiveEntry {
        /// The name in the archive.
        entry: String,
        /// What is wrong with it.
        why: &'static str,
    },
    /// The report could not be written into any folder.
    #[error("cannot write the report: {0}")]
    Report(#[source] std::io::Error),
    /// The launch file is not the JSON its schema describes.
    #[error("invalid launch file: {0}")]
    LaunchFile(#[source] serde_json::Error),
    /// The status file is not the JSON its schema describes.
    #[error("invalid status file: {0}")]
    StatusFile(#[source] serde_json::Error),
    /// The settings file is not valid TOML, or its version is not a number.
    #[error("invalid settings file: {0}")]
    ConfigFile(#[source] toml::de::Error),
    /// A file has the schema of another version of SixM.
    #[error("{file} has schema {found}, this version reads {expected}")]
    SchemaVersion {
        /// Which file.
        file: &'static str,
        /// The version it has.
        found: u32,
        /// The version that can be read.
        expected: u32,
    },
    /// The launch file was written too long ago, or too far in the future, to be
    /// for this start.
    #[error("the launch file is {} s away from now, it may no longer be used", .age.as_secs())]
    StaleLaunch {
        /// Distance between its date and now.
        age: Duration,
        /// Which launch it was.
        nonce: Uuid,
    },
    /// The launch file names no valid server.
    #[error("invalid server address: {0}")]
    Address(#[from] AddressError),
    /// The client that reports was not started by this launch.
    #[error(
        "the client answers launch {}, not {expected}",
        .found.map_or_else(|| "none".to_owned(), |nonce| nonce.to_string())
    )]
    NonceMismatch {
        /// The nonce that was written.
        expected: Uuid,
        /// The nonce in the status file.
        found: Option<Uuid>,
    },
    /// An underlying I/O operation failed.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// The result type used by `sixm-layers`.
pub type Result<T> = std::result::Result<T, Error>;

/// Errors from folder resolution; they are part of [`enum@Error`].
pub type LocateError = Error;

/// Errors from fingerprint scoring; they are part of [`enum@Error`].
pub type DetectError = Error;
