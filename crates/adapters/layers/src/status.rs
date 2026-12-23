//! The launcher's view of the client status file (observability.md §4).
//!
//! `sixm-host` writes the file and replaces it atomically; this module only reads
//! it. The client may be older than the launcher, so every field that came later
//! is optional.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use serde::Deserialize;
use uuid::Uuid;

use crate::error::{Error, Result};
use crate::handoff::schema_of;

/// The schema version this launcher reads.
pub const STATUS_SCHEMA: u32 = 1;
/// How often [`watch`] looks at the file (initial).
const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// How far the client got.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// The DLL is loaded.
    Loading,
    /// The game image was found.
    ImageFound,
    /// The game can be called.
    GameApiReady,
    /// The game runs.
    InGame,
    /// The process is ending cleanly.
    ShuttingDown,
}

/// What became of this copy of the DLL.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoaderState {
    /// Starting.
    Initialising,
    /// It is the one that runs.
    Initialised,
    /// Another copy was first, so this one does nothing.
    InertSecondInstance,
    /// The game build is not supported.
    UnsupportedBuild,
    /// No game image appeared.
    ImageNotFound,
}

/// The connection to the server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerState {
    /// Not started.
    #[default]
    None,
    /// In progress.
    Connecting,
    /// Joined.
    Connected,
    /// Refused by the server; [`Status::last_error`] says why.
    Refused,
}

/// The game build the client found.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct GameBuild {
    /// PE `TimeDateStamp`.
    pub pe_timestamp: u64,
    /// `sha256:` and the digest of the image.
    pub image_hash: String,
}

/// A failure the client reports.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ClientError {
    /// Stable identifier, such as `unknown-build`.
    pub code: String,
    /// Text for the user.
    pub message: String,
    /// The resource at fault, if one is.
    #[serde(default)]
    pub resource: Option<String>,
    /// The key of a server the user has not confirmed yet.
    #[serde(default)]
    pub fingerprint: Option<String>,
}

/// The status file.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Status {
    /// Version of the schema.
    pub schema: u32,
    /// How far the client got.
    pub phase: Phase,
    /// What became of the DLL.
    pub loader_state: LoaderState,
    /// The game process.
    pub pid: u32,
    /// When the file was written, in Unix milliseconds.
    pub written_unix_ms: u64,
    /// The DLL that was loaded.
    pub dll_path: PathBuf,
    /// Its version.
    pub dll_version: String,
    /// The commit it was built from.
    #[serde(default)]
    pub commit: Option<String>,
    /// The layer profile it recognised.
    pub host_profile: String,
    /// The game build, once the image is found.
    #[serde(default)]
    pub game_build: Option<GameBuild>,
    /// The wire protocol it speaks.
    pub protocol_version: u32,
    /// The nonce of the launch file it consumed.
    #[serde(default)]
    pub launch_nonce: Option<Uuid>,
    /// The server it was told to join.
    #[serde(default)]
    pub server_address: Option<String>,
    /// The connection to that server.
    #[serde(default)]
    pub server_state: ServerState,
    /// The last failure.
    #[serde(default)]
    pub last_error: Option<ClientError>,
}

impl Status {
    /// Checks that this client was started by the launch `nonce` belongs to.
    pub fn check_launch(&self, nonce: Uuid) -> Result<()> {
        if self.launch_nonce == Some(nonce) {
            Ok(())
        } else {
            Err(Error::NonceMismatch {
                expected: nonce,
                found: self.launch_nonce,
            })
        }
    }

    /// Whether `other` says the same thing, whenever it was written.
    fn same_as(&self, other: &Self) -> bool {
        let written_unix_ms = self.written_unix_ms;
        *self
            == Self {
                written_unix_ms,
                ..other.clone()
            }
    }
}

/// Reads the status file. `None` when no client wrote one yet.
pub fn read(path: &Path) -> Result<Option<Status>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let schema = schema_of(&bytes).map_err(Error::StatusFile)?;
    if schema != STATUS_SCHEMA {
        return Err(Error::SchemaVersion {
            file: "the status file",
            found: schema,
            expected: STATUS_SCHEMA,
        });
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(Error::StatusFile)
}

/// A running [`watch`]. Dropping it stops the thread.
pub struct WatchHandle {
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for WatchHandle {
    fn drop(&mut self) {
        // Closing the channel is the signal.
        self.stop = None;
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            tracing::error!("the status watcher panicked");
        }
    }
}

/// Calls `sink` from a thread of its own with the current status, then each time
/// the client reports something new. A rewrite that only changes the date is not.
///
/// The file is polled, so of two changes within a quarter of a second only the
/// second is seen. A file that cannot be read is logged once and tried again.
pub fn watch(path: &Path, mut sink: impl FnMut(Status) + Send + 'static) -> Result<WatchHandle> {
    let path = path.to_path_buf();
    let (stop, stopped) = mpsc::channel::<()>();
    let thread = std::thread::Builder::new()
        .name("sixm-status".to_owned())
        .spawn(move || {
            let mut last: Option<Status> = None;
            let mut failing = false;
            loop {
                match read(&path) {
                    Ok(status) => {
                        failing = false;
                        if let Some(status) = status
                            && !last.as_ref().is_some_and(|last| last.same_as(&status))
                        {
                            sink(status.clone());
                            last = Some(status);
                        }
                    }
                    Err(error) if !failing => {
                        failing = true;
                        tracing::warn!(%error, path = %path.display(), "status file unreadable");
                    }
                    Err(_) => {}
                }
                if stopped.recv_timeout(POLL_INTERVAL) != Err(RecvTimeoutError::Timeout) {
                    return;
                }
            }
        })?;
    Ok(WatchHandle {
        stop: Some(stop),
        thread: Some(thread),
    })
}
