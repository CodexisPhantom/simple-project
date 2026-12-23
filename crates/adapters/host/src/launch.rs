//! The launch the launcher prepared: which server to join, and what becomes of it (launcher.md §9.2).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::SystemTime;

use sixm_layers::{ConnectTarget, Error, handoff};
use sixm_telemetry::paths;

use crate::status::{ClientError, ClientStatus, ServerState};

/// Holds the path of the launch file, for a user who starts the layer by hand.
pub const LAUNCH_ENV: &str = "SIXM_LAUNCH";

static CONNECTOR: OnceLock<Connector> = OnceLock::new();

/// Joins the server of a [`Launch`]. It is called on the worker thread and is not to block it.
pub type Connector = fn(Launch);

/// A server to join.
pub struct Launch {
    /// Its name or IP address.
    pub host: String,
    /// Its UDP port.
    pub port: u16,
    /// What the player is called there.
    pub player: String,
    /// The build of the game, as the name of its build data file.
    pub build: String,
    /// Where to tell how it goes.
    pub report: Report,
}

/// Tells the launcher how the connection is doing, through the status file.
#[derive(Clone)]
pub struct Report(Arc<Mutex<(ClientStatus, PathBuf)>>);

impl Report {
    /// Reports in `status`, in the status file of the folder `dir`.
    pub fn new(status: ClientStatus, dir: PathBuf) -> Self {
        Self(Arc::new(Mutex::new((status, dir))))
    }

    /// The connection is now `state`, because of `error` if there is one.
    pub fn server(&self, state: ServerState, error: Option<ClientError>) {
        let (status, dir) = &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        (status.server_state, status.last_error) = (state, error);
        if let Err(error) = status.write_in(dir) {
            tracing::warn!(%error, "the launcher does not hear of the connection");
        }
    }
}

/// Who joins the servers. The app sets it before the worker starts.
pub fn set_connector(connector: Connector) {
    let _ = CONNECTOR.set(connector);
}

/// The connector of the app, if it has one.
pub fn connector() -> Option<Connector> {
    CONNECTOR.get().copied()
}

/// The folder with the launch file.
pub fn folder() -> PathBuf {
    folder_from(std::env::var_os(LAUNCH_ENV).map(PathBuf::from))
}

fn folder_from(file: Option<PathBuf>) -> PathBuf {
    file.as_deref()
        .and_then(Path::parent)
        .filter(|folder| !folder.as_os_str().is_empty())
        .map_or_else(paths::launch_dir, Path::to_path_buf)
}

/// Takes the launch file in `dir`, which works once, and notes in `status` what it was. `None` when
/// there is no server to join.
pub fn take(dir: &Path, now: SystemTime, status: &mut ClientStatus) -> Option<ConnectTarget> {
    match handoff::consume(dir, now) {
        Ok(Some(launch)) => {
            tracing::info!("launch file taken: {launch}");
            status.launch_nonce = Some(launch.nonce.to_string());
            status.server_address = Some(launch.target.to_string());
            Some(launch.target)
        }
        Ok(None) => {
            tracing::info!(dir = %dir.display(), "no launch file: this client joins no server");
            None
        }
        Err(error) => {
            tracing::warn!(%error, "the launch file is refused: this client joins no server");
            let code = match error {
                Error::StaleLaunch { .. } => "stale-launch",
                _ => "bad-launch-file",
            };
            status.last_error = Some(ClientError::new(code, &error));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sixm_layers::status::{self as launcher, ServerState as Seen};
    use sixm_layers::{Channel, ConnectOrigin, LaunchRequest};

    use super::*;
    use crate::status::STATUS_FILE_NAME;

    fn temp_dir(tag: &str) -> PathBuf {
        let name = format!("sixm-host-launch-{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn status() -> ClientStatus {
        ClientStatus::new(String::new(), PathBuf::new(), PathBuf::new(), None, "larp")
    }

    /// Puts a launch file into `dir`, as the launcher does.
    fn launch(dir: &Path, now: SystemTime) -> LaunchRequest {
        let target = "play.example.net:1234".parse().expect("address");
        let (origin, version) = (ConnectOrigin::Field, semver::Version::new(0, 1, 0));
        let request = LaunchRequest::new(target, origin, Channel::Stable, version, now);
        handoff::write_pending(&request, dir).expect("launch file");
        request
    }

    #[test]
    fn startup_consumes_the_launch_file_before_connecting() {
        let dir = temp_dir("startup");
        let now = SystemTime::now();
        let request = launch(&dir, now);
        let mut status = status();
        let target = take(&dir, now, &mut status).expect("a server");
        assert!(!dir.join(handoff::PENDING_FILE).exists());
        assert!(dir.join(handoff::USED_FILE).exists());
        assert_eq!(
            (target.host().as_str(), target.port()),
            ("play.example.net", 1234)
        );

        let seen = || {
            let read = launcher::read(&dir.join(STATUS_FILE_NAME));
            read.expect("a file the launcher reads").expect("a file")
        };
        let report = Report::new(status, dir.clone());
        report.server(ServerState::Connecting, None);
        assert_eq!(seen().server_state, Seen::Connecting);
        assert_eq!(
            seen().server_address.as_deref(),
            Some("play.example.net:1234")
        );
        seen().check_launch(request.nonce).expect("the same launch");

        let full = ClientError::new("server-full", &"8 of 8 players");
        report.server(ServerState::Refused, Some(full));
        assert_eq!(seen().server_state, Seen::Refused);
        assert_eq!(seen().last_error.expect("reason").message, "8 of 8 players");

        // Another start finds nothing to join.
        assert_eq!(take(&dir, now, &mut self::status()), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_or_broken_launch_file_is_told_and_joins_nothing() {
        let dir = temp_dir("stale");
        let now = SystemTime::now();
        launch(&dir, now);
        let late = now + handoff::FRESHNESS + Duration::from_secs(2);
        let mut stale = status();
        assert_eq!(take(&dir, late, &mut stale), None);
        assert_eq!(stale.last_error.expect("reason").code, "stale-launch");
        assert_eq!(stale.server_address, None);

        std::fs::write(dir.join(handoff::PENDING_FILE), "{").expect("file");
        let mut broken = status();
        assert_eq!(take(&dir, now, &mut broken), None);
        assert_eq!(broken.last_error.expect("reason").code, "bad-launch-file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_variable_names_the_file_and_not_its_folder() {
        let file = Path::new("some").join("where").join(handoff::PENDING_FILE);
        assert_eq!(folder_from(Some(file)), Path::new("some").join("where"));
        for nothing in [None, Some(PathBuf::new()), Some("pending.json".into())] {
            assert_eq!(folder_from(nothing), paths::launch_dir());
        }
    }
}
