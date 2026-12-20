//! The client status file (observability.md §4).
//!
//! The spike writes the phases up to `in_game` and replaces `status\sixm-client.json`
//! atomically: write the JSON to `sixm-client.json.tmp`, then `MoveFileExW` it over the
//! target with `MOVEFILE_REPLACE_EXISTING`. The launcher read half is M5-007.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};
use sixm_telemetry::Clock;
use sixm_telemetry::SystemClock;
use sixm_telemetry::crash::record;
use sixm_telemetry::paths;

use crate::error::Result;
use crate::ffi;

/// Status file schema version (observability.md §4).
pub const STATUS_SCHEMA: u32 = 1;
/// Protocol version recorded in the status file until `sixm-proto` exists.
pub const PROTOCOL_VERSION: u32 = 1;
/// Status file name inside `status\`.
pub const STATUS_FILE_NAME: &str = "sixm-client.json";
/// Temporary name used for the atomic replace.
const STATUS_TMP_NAME: &str = "sixm-client.json.tmp";
static CURRENT_PHASE: AtomicU8 = AtomicU8::new(Phase::Loading.code());

/// Client lifecycle phase (observability.md §4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// The DLL loaded and the worker is starting.
    Loading,
    /// A game image candidate was selected (spike placeholder).
    ImageFound,
    /// The game API is ready (spike placeholder).
    GameApiReady,
    /// The client is in game.
    InGame,
    /// The client is shutting down cleanly.
    ShuttingDown,
}

impl Phase {
    const fn code(self) -> u8 {
        match self {
            Self::Loading => 0,
            Self::ImageFound => 1,
            Self::GameApiReady => 2,
            Self::InGame => 3,
            Self::ShuttingDown => 4,
        }
    }

    const fn from_code(code: u8) -> Self {
        match code {
            1 => Self::ImageFound,
            2 => Self::GameApiReady,
            3 => Self::InGame,
            4 => Self::ShuttingDown,
            _ => Self::Loading,
        }
    }

    /// The string written under `phase` in the status file and crash record.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Loading => record::PHASE_LOADING,
            Self::ImageFound => record::PHASE_IMAGE_FOUND,
            Self::GameApiReady => record::PHASE_GAME_API_READY,
            Self::InGame => record::PHASE_IN_GAME,
            Self::ShuttingDown => record::PHASE_SHUTTING_DOWN,
        }
    }
}

/// Loader state value (observability.md §4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoaderState {
    /// The worker is still bringing up the DLL.
    Initialising,
    /// The first copy of the DLL owns the instance mutex.
    Initialised,
    /// A second copy found the mutex taken and stayed inert.
    InertSecondInstance,
    /// The game build is not in build data (refuse, D12).
    UnsupportedBuild,
    /// No game image was found before the timeout.
    ImageNotFound,
}

/// The client status file document (observability.md §4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientStatus {
    /// Schema version, currently [`STATUS_SCHEMA`].
    pub schema: u32,
    /// Current lifecycle phase.
    pub phase: Phase,
    /// Process id of the game process.
    pub pid: u32,
    /// Unix milliseconds when the DLL worker started.
    pub started_unix_ms: u64,
    /// Unix milliseconds when the file was written.
    pub written_unix_ms: u64,
    /// Full path of the loaded `sixm-client.dll`.
    pub dll_path: String,
    /// Version of the loaded DLL.
    pub dll_version: String,
    /// Git commit, when the build embeds one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Host profile name from [`crate::profile::active`].
    pub host_profile: String,
    /// Game build identity, once image discovery exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_build: Option<GameBuild>,
    /// Protocol version.
    pub protocol_version: u32,
    /// Loader state.
    pub loader_state: LoaderState,
    /// Log directory.
    pub log_dir: String,
    /// Dump directory.
    pub dump_dir: String,
    /// Current log file name, when file logging is active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_file: Option<String>,
}

/// Game build identity object nested under `game_build` (observability.md §4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameBuild {
    /// PE `TimeDateStamp`.
    pub pe_timestamp: u64,
    /// `sha256:` plus the hex digest of the headers and CodeView record.
    pub image_hash: String,
}

impl ClientStatus {
    /// Build the status document for the current process.
    pub fn new(
        dll_path: String,
        log_dir: PathBuf,
        dump_dir: PathBuf,
        log_file: Option<String>,
    ) -> Self {
        let started_unix_ms = now_unix_ms();
        Self {
            schema: STATUS_SCHEMA,
            phase: Phase::Loading,
            pid: std::process::id(),
            started_unix_ms,
            written_unix_ms: started_unix_ms,
            dll_path,
            dll_version: env!("CARGO_PKG_VERSION").to_owned(),
            commit: None,
            host_profile: crate::profile::active().name.to_owned(),
            game_build: None,
            protocol_version: PROTOCOL_VERSION,
            loader_state: LoaderState::Initialising,
            log_dir: log_dir.to_string_lossy().into_owned(),
            dump_dir: dump_dir.to_string_lossy().into_owned(),
            log_file,
        }
    }

    /// Change the lifecycle phase; call [`Self::write`] to persist it.
    pub fn set_phase(&mut self, phase: Phase) {
        self.phase = phase;
    }

    /// Change the loader state; call [`Self::write`] to persist it.
    pub fn set_loader_state(&mut self, loader_state: LoaderState) {
        self.loader_state = loader_state;
    }

    /// Atomically replace the status file under [`paths::status_dir`].
    pub fn write(&self) -> Result<()> {
        self.write_in(&paths::status_dir())
    }

    /// Atomically replace the status file in `dir` (test seam and explicit root).
    pub fn write_in(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        let mut document = self.clone();
        document.written_unix_ms = now_unix_ms();
        let bytes = serde_json::to_vec_pretty(&document)?;

        let tmp = dir.join(STATUS_TMP_NAME);
        let target = dir.join(STATUS_FILE_NAME);
        std::fs::write(&tmp, bytes)?;

        let tmp_wide = ffi::wide_path(&tmp);
        let target_wide = ffi::wide_path(&target);
        // SAFETY: both pointers are valid NUL-terminated UTF-16 strings for the duration of the call.
        let replaced = unsafe {
            windows_sys::Win32::Storage::FileSystem::MoveFileExW(
                tmp_wide.as_ptr(),
                target_wide.as_ptr(),
                windows_sys::Win32::Storage::FileSystem::MOVEFILE_REPLACE_EXISTING,
            )
        };
        if replaced == 0 {
            let error = crate::error::last_error("MoveFileExW(status)");
            let _ = std::fs::remove_file(&tmp);
            return Err(error);
        }
        CURRENT_PHASE.store(self.phase.code(), Ordering::Release);
        Ok(())
    }
}

/// The last phase written to the status file, read by the crash record.
pub fn current_phase() -> Phase {
    Phase::from_code(CURRENT_PHASE.load(Ordering::Acquire))
}

/// The string form of [`current_phase`].
pub fn current_phase_str() -> &'static str {
    current_phase().as_str()
}

fn now_unix_ms() -> u64 {
    u64::try_from(SystemClock.unix_ms()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::{
        ClientStatus, LoaderState, Phase, STATUS_FILE_NAME, STATUS_SCHEMA, current_phase,
        current_phase_str,
    };
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Mutex, PoisonError};

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);
    // Both tests exercise the process-wide CURRENT_PHASE written by write_in.
    static STATUS_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn temp_dir(tag: &str) -> PathBuf {
        let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "sixm-host-status-{tag}-{}-{id}",
            std::process::id()
        ))
    }

    fn sample_status() -> ClientStatus {
        ClientStatus::new(
            r"C:\mods\sixm-client.dll".to_owned(),
            PathBuf::from(r"C:\SixM\logs\client"),
            PathBuf::from(r"C:\SixM\dumps"),
            Some("client-1.2026-12-16.log".to_owned()),
        )
    }

    #[test]
    fn status_round_trips_the_documented_schema() {
        let _guard = STATUS_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let _profile_guard = crate::profile::PROFILE_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let dir = temp_dir("roundtrip");
        let status = sample_status();
        status.write_in(&dir).expect("write status");
        let bytes = std::fs::read(dir.join(STATUS_FILE_NAME)).expect("read status");
        let parsed: ClientStatus = serde_json::from_slice(&bytes).expect("parse status");
        assert_eq!(parsed.schema, STATUS_SCHEMA);
        assert_eq!(parsed.phase, Phase::Loading);
        assert_eq!(parsed.loader_state, LoaderState::Initialising);
        assert_eq!(parsed.dll_path, r"C:\mods\sixm-client.dll");
        assert_eq!(parsed.dll_version, env!("CARGO_PKG_VERSION"));
        assert_eq!(parsed.host_profile, "larp");
        assert_eq!(parsed.protocol_version, 1);
        assert!(parsed.written_unix_ms >= parsed.started_unix_ms);
        assert!(!dir.join("sixm-client.json.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_replace_leaves_no_partial_file_and_advances_phase() {
        let _guard = STATUS_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let _profile_guard = crate::profile::PROFILE_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let dir = temp_dir("replace");
        let mut status = sample_status();
        status.write_in(&dir).expect("first write");
        status.set_phase(Phase::GameApiReady);
        status.set_loader_state(LoaderState::Initialised);
        status.write_in(&dir).expect("second write");
        assert!(!dir.join("sixm-client.json.tmp").exists());
        let parsed: ClientStatus =
            serde_json::from_slice(&std::fs::read(dir.join(STATUS_FILE_NAME)).expect("read"))
                .expect("parse");
        assert_eq!(parsed.phase, Phase::GameApiReady);
        assert_eq!(parsed.loader_state, LoaderState::Initialised);
        assert_eq!(current_phase(), Phase::GameApiReady);
        assert_eq!(current_phase_str(), "game_api_ready");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn all_phase_strings_match_the_documented_names() {
        assert_eq!(Phase::Loading.as_str(), "loading");
        assert_eq!(Phase::ImageFound.as_str(), "image_found");
        assert_eq!(Phase::GameApiReady.as_str(), "game_api_ready");
        assert_eq!(Phase::InGame.as_str(), "in_game");
        assert_eq!(Phase::ShuttingDown.as_str(), "shutting_down");
    }
}
