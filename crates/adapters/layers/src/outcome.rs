//! What a start of the game came to, from the status file and what the launcher knows (launcher.md
//! §9.4).
//!
//! It has no opinion on how long something may take: a cold start compiles for minutes, so a phase
//! that does not move is not a failure while the process lives.

use std::path::{Path, PathBuf};

use semver::Version;
use uuid::Uuid;

use crate::handoff::TICKET_EXPIRED;
use crate::status::{ClientError, GameBuild, LoaderState, ServerState, Status};

/// What the launcher knows of the start it made.
#[derive(Clone, Copy, Debug)]
pub struct Launch<'a> {
    /// The DLL it installed.
    pub dll_path: &'a Path,
    /// The version of that DLL.
    pub dll_version: &'a Version,
    /// The process it started.
    pub pid: u32,
    /// The nonce of the launch file it wrote.
    pub nonce: Uuid,
    /// Whether the process still runs.
    pub is_running: bool,
}

/// What a start came to so far.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The process runs and no client has reported.
    Waiting,
    /// The installed client runs. [`Status::phase`] says how far it is.
    Runs,
    /// The installed client runs, and the file has another version than the launcher installed. An
    /// update helps.
    OtherVersion {
        /// The version that runs.
        running: String,
    },
    /// Another copy of the client runs, so whatever it reports is not about the installed one. It has
    /// to go before the next start ([`shadow`](crate::shadow)).
    Shadowed {
        /// The copy that runs.
        loaded: PathBuf,
        /// The one that should.
        installed: PathBuf,
    },
    /// There are two copies in the process, and this one does nothing. The scan finds them.
    SecondInstance,
    /// The process ended before a client reported: the layer did not load it, or it broke right away.
    DidNotLoad,
    /// The client does not know this build of the game. Trying again changes nothing.
    UnsupportedBuild {
        /// What it found.
        build: Option<GameBuild>,
    },
    /// The layer loaded no game that the client could find.
    ImageNotFound,
    /// The client waits until the user has confirmed the key of this server.
    NewServer {
        /// The key, as 64 hexadecimal digits.
        fingerprint: String,
    },
    /// The client waits for a launch file with another ticket: the one it has got too old.
    TicketExpired,
    /// There is no connection: the server does not let the player in, or it is not reached, or it is
    /// over.
    Refused {
        /// Its reason.
        reason: Option<ClientError>,
    },
}

impl Outcome {
    /// Whether this start is over and the user has to do something. [`Self::OtherVersion`] is only a
    /// hint.
    pub fn is_failure(&self) -> bool {
        !matches!(
            self,
            Self::Waiting
                | Self::Runs
                | Self::OtherVersion { .. }
                | Self::NewServer { .. }
                | Self::TicketExpired
        )
    }
}

/// Compares the start with what the client reports. `status` is `None` without a status file.
pub fn outcome(launch: &Launch<'_>, status: Option<&Status>) -> Outcome {
    // The launcher deletes the file before it starts the game. One of another process is therefore
    // from a game that somebody else started.
    let is_ours = |it: &&Status| it.pid == launch.pid || it.launch_nonce == Some(launch.nonce);
    let Some(status) = status.filter(is_ours) else {
        return match launch.is_running {
            true => Outcome::Waiting,
            false => Outcome::DidNotLoad,
        };
    };
    if status.loader_state == LoaderState::InertSecondInstance {
        return Outcome::SecondInstance;
    }
    // Before all else it says: an old copy may not know this build or this server.
    if !is_same_file(&status.dll_path, launch.dll_path) {
        return Outcome::Shadowed {
            loaded: status.dll_path.clone(),
            installed: launch.dll_path.to_owned(),
        };
    }
    match status.loader_state {
        LoaderState::UnsupportedBuild => {
            let build = status.game_build.clone();
            return Outcome::UnsupportedBuild { build };
        }
        LoaderState::ImageNotFound => return Outcome::ImageNotFound,
        _ => {}
    }
    let reason = status.last_error.clone();
    match (status.server_state, reason) {
        // An error, and no connection that is on its way or there.
        (ServerState::Refused, reason) | (ServerState::None, reason @ Some(_)) => {
            if reason.as_ref().is_some_and(|it| it.code == TICKET_EXPIRED) {
                return Outcome::TicketExpired;
            }
            let new = reason.as_ref().filter(|it| it.code == "new-server");
            return match new.and_then(|it| it.fingerprint.clone()) {
                Some(fingerprint) => Outcome::NewServer { fingerprint },
                None => Outcome::Refused { reason },
            };
        }
        _ => {}
    }
    if status.dll_version != launch.dll_version.to_string() {
        let running = status.dll_version.clone();
        return Outcome::OtherVersion { running };
    }
    Outcome::Runs
}

/// Whether two paths of Windows name the same file. The client reports the name that the loader gave
/// it, which may have other letters and the prefix for long paths. Under Proton it has a path of the
/// whole disk as `Z:`, where the launcher says `/`.
fn is_same_file(one: &Path, other: &Path) -> bool {
    let plain = |path: &Path| {
        let path = path.to_string_lossy().replace('/', "\\").to_lowercase();
        let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
        path.strip_prefix("z:").unwrap_or(path).to_owned()
    };
    plain(one) == plain(other)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::is_same_file;

    #[test]
    fn under_proton_z_is_the_whole_disk() {
        let installed = Path::new("/home/ana/clancy/mods/sixm-client.dll");
        let loaded = Path::new(r"Z:\home\ana\clancy\mods\sixm-client.dll");
        assert!(is_same_file(loaded, installed));
        assert!(!is_same_file(
            Path::new(r"C:\home\ana\clancy\mods\sixm-client.dll"),
            installed
        ));
    }
}
