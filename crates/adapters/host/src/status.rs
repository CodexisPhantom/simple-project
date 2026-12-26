//! The client status file (observability.md §4).
//!
//! `status\sixm-client.json` is replaced as a whole: the JSON goes to `sixm-client.json.tmp`, which is
//! then renamed over it. Only the worker writes it, never the thread of the game. The launcher reads it
//! with `sixm_layers::status`.

use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};
use sixm_proto::{PROTOCOL, encode_version};
use sixm_telemetry::Clock;
use sixm_telemetry::SystemClock;
use sixm_telemetry::crash::record;
use sixm_telemetry::paths;

use crate::error::Result;

/// Status file schema version (observability.md §4).
pub const STATUS_SCHEMA: u32 = 1;
/// Status file name inside `status\`.
pub const STATUS_FILE_NAME: &str = "sixm-client.json";
/// Temporary name used for the atomic replace.
const STATUS_TMP_NAME: &str = "sixm-client.json.tmp";
static CURRENT_PHASE: AtomicU8 = AtomicU8::new(Phase::Loading.code());

/// Client lifecycle phase (observability.md §4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// The DLL loaded and the worker is starting.
    Loading,
    /// A game image candidate was selected.
    ImageFound,
    /// The game API is ready.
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
    /// Name of the host profile.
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
    /// The nonce of the launch file this client took.
    #[serde(default)]
    pub launch_nonce: Option<String>,
    /// The server that file names.
    #[serde(default)]
    pub server_address: Option<String>,
    /// The connection to that server.
    #[serde(default)]
    pub server_state: ServerState,
    /// Why the client does nothing, or is not on a server.
    #[serde(default)]
    pub last_error: Option<ClientError>,
}

/// The connection to the server (launcher.md §9.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerState {
    /// There is none.
    #[default]
    None,
    /// On the way.
    Connecting,
    /// The server admitted this client.
    Connected,
    /// It did not come about; [`ClientStatus::last_error`] says why.
    Refused,
}

/// A failure for the launcher to show (launcher.md §9).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientError {
    /// What the launcher knows it by, such as `unknown-build`.
    pub code: String,
    /// What the user reads.
    pub message: String,
    /// The key of a server the user has not confirmed yet (security.md §7.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
}

impl ClientError {
    /// `reason`, which the launcher knows by `code`.
    pub fn new(code: &str, reason: &dyn Display) -> Self {
        Self {
            code: code.to_owned(),
            message: reason.to_string(),
            fingerprint: None,
        }
    }
}

/// Game build identity object nested under `game_build` (observability.md §4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameBuild {
    /// PE `TimeDateStamp`.
    pub pe_timestamp: u64,
    /// `sha256:` plus the hex digest of the PE headers.
    pub image_hash: String,
}

impl ClientStatus {
    /// Build the status document for the current process.
    pub fn new(
        dll_path: String,
        log_dir: PathBuf,
        dump_dir: PathBuf,
        log_file: Option<String>,
        host_profile: &str,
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
            // The release build sets it.
            commit: option_env!("SIXM_COMMIT").map(str::to_owned),
            host_profile: host_profile.to_owned(),
            game_build: None,
            protocol_version: encode_version(PROTOCOL).into(),
            loader_state: LoaderState::Initialising,
            log_dir: log_dir.to_string_lossy().into_owned(),
            dump_dir: dump_dir.to_string_lossy().into_owned(),
            log_file,
            launch_nonce: None,
            server_address: None,
            server_state: ServerState::None,
            last_error: None,
        }
    }

    /// Goes on to `phase`; call [`Self::write`] to persist it. There is no way back to an earlier one.
    pub fn set_phase(&mut self, phase: Phase) {
        if phase < self.phase {
            tracing::warn!(from = ?self.phase, to = ?phase, "the phase does not go back");
            return;
        }
        self.phase = phase;
    }

    /// The client does nothing from now on; call [`Self::write`] to persist it.
    pub fn refuse(&mut self, loader_state: LoaderState, code: &str, reason: &dyn Display) {
        self.loader_state = loader_state;
        self.last_error = Some(ClientError::new(code, reason));
    }

    /// The game build is one the client does not work with (D12).
    pub fn refuse_build(&mut self, reason: &sixm_gta6::Error) {
        let code = match reason {
            sixm_gta6::Error::UnknownBuild { .. } => "unknown-build",
            _ => "unusable-build-data",
        };
        self.refuse(LoaderState::UnsupportedBuild, code, reason);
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
        std::fs::rename(&tmp, target).inspect_err(|_| _ = std::fs::remove_file(&tmp))?;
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
        ClientStatus, GameBuild, Phase, STATUS_FILE_NAME, STATUS_TMP_NAME, ServerState,
        current_phase, current_phase_str,
    };
    use sixm_gta6::{BuildData, BuildId, Gta6Config};
    use sixm_layers::status::{self as launcher, Status};
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    const DOCS: &str = include_str!("../../../../docs/plan/observability.md");

    /// A folder of its own for one test.
    fn temp_dir(tag: &str) -> PathBuf {
        let name = format!("sixm-host-status-{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn sample_status() -> ClientStatus {
        ClientStatus::new(
            r"C:\mods\sixm-client.dll".to_owned(),
            PathBuf::from(r"C:\SixM\logs\client"),
            PathBuf::from(r"C:\SixM\dumps"),
            Some("client-1.2026-12-16.log".to_owned()),
            "larp",
        )
    }

    /// What the launcher makes of `status`.
    fn read_by_launcher(tag: &str, status: &ClientStatus) -> Status {
        let dir = temp_dir(tag);
        status.write_in(&dir).expect("write status");
        let read = launcher::read(&dir.join(STATUS_FILE_NAME));
        let _ = std::fs::remove_dir_all(&dir);
        read.expect("a file the launcher reads").expect("a file")
    }

    fn keys(json: &str) -> BTreeSet<String> {
        let value: serde_json::Value = serde_json::from_str(json).expect("json");
        value.as_object().expect("object").keys().cloned().collect()
    }

    #[test]
    fn status_round_trips_every_documented_key() {
        let mut status = sample_status();
        status.commit = Some("7434e5c".to_owned());
        status.game_build = Some(GameBuild {
            pe_timestamp: 1_794_606_036,
            image_hash: "sha256:9f2c".to_owned(),
        });
        status.launch_nonce = Some("0b9f2f4e-5a53-4b1c-9d5e-0d8f3c1f6a11".to_owned());
        status.server_address = Some("play.example.net:30210".to_owned());
        status.server_state = ServerState::Connected;
        let written = serde_json::to_string(&status).expect("json");
        let (_, section) = DOCS
            .split_once("## 4. The client status file")
            .expect("section");
        let (_, block) = section.split_once("```json").expect("block");
        let (documented, _) = block.split_once("```").expect("end of the block");
        assert_eq!(keys(&written), keys(documented));
        let back: ClientStatus = serde_json::from_str(&written).expect("parse");
        assert_eq!(back, status);

        let seen = read_by_launcher("roundtrip", &status);
        assert_eq!(seen.phase, launcher::Phase::Loading);
        assert_eq!(seen.loader_state, launcher::LoaderState::Initialising);
        assert_eq!(seen.dll_path, PathBuf::from(&status.dll_path));
        assert_eq!(seen.protocol_version, 3);
        assert_eq!(seen.commit, status.commit);
        assert_eq!(seen.last_error, None);
    }

    #[test]
    fn atomic_replace_leaves_no_tmp_file() {
        let dir = temp_dir("replace");
        // A folder in the place of the file makes the rename fail.
        let target = dir.join(STATUS_FILE_NAME);
        std::fs::create_dir_all(target.join("in the way")).expect("folder");
        sample_status()
            .write_in(&dir)
            .expect_err("nothing to replace");
        assert!(!dir.join(STATUS_TMP_NAME).exists());

        std::fs::remove_dir_all(&target).expect("folder");
        for _ in 0..2 {
            sample_status().write_in(&dir).expect("write");
            assert!(target.is_file());
            assert!(!dir.join(STATUS_TMP_NAME).exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn phase_order_is_monotonic() {
        let mut status = sample_status();
        for phase in [
            Phase::ImageFound,
            Phase::GameApiReady,
            Phase::InGame,
            Phase::InGame,
        ] {
            status.set_phase(phase);
            assert_eq!(status.phase, phase);
        }
        status.set_phase(Phase::ImageFound);
        assert_eq!(status.phase, Phase::InGame);
        status.set_phase(Phase::ShuttingDown);
        assert_eq!(status.phase, Phase::ShuttingDown);
    }

    #[test]
    fn unknown_build_writes_unsupported_build_with_the_computed_id() {
        let build = BuildId {
            timestamp: 1_700_000_000,
            headers_sha256: [0xab; 32],
            guid: [0; 16],
            age: 1,
        };
        let error = BuildData::load(&build, &Gta6Config::default()).expect_err("unknown build");
        let mut status = sample_status();
        status.set_phase(Phase::ImageFound);
        status.refuse_build(&error);

        let seen = read_by_launcher("unknown", &status);
        assert_eq!(seen.loader_state, launcher::LoaderState::UnsupportedBuild);
        assert_eq!(seen.phase, launcher::Phase::ImageFound);
        let shown = seen.last_error.expect("reason");
        assert_eq!(shown.code, "unknown-build");
        let id = "unknown build 1700000000-abababababababab";
        assert!(shown.message.starts_with(id), "{}", shown.message);
    }

    #[test]
    fn all_phase_strings_match_the_documented_names() {
        assert_eq!(Phase::Loading.as_str(), "loading");
        assert_eq!(Phase::ImageFound.as_str(), "image_found");
        assert_eq!(Phase::GameApiReady.as_str(), "game_api_ready");
        assert_eq!(Phase::InGame.as_str(), "in_game");
        assert_eq!(Phase::ShuttingDown.as_str(), "shutting_down");
        assert_eq!(current_phase_str(), current_phase().as_str());
    }
}
