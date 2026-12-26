//! The launch the launcher prepared: which server to join, and what becomes of it (launcher.md §9.2).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sixm_common::{Config, Role};
use sixm_layers::handoff::TICKET_FRESHNESS;
use sixm_layers::{Error, LaunchRequest, handoff};
use sixm_telemetry::{Clock, SystemClock, paths};

use crate::status::{ClientError, ClientStatus, ServerState};

/// Holds the path of the launch file, for a user who starts the layer by hand.
pub const LAUNCH_ENV: &str = "SIXM_LAUNCH";

/// The code of a launch file that was taken too late.
pub const STALE: &str = "stale-launch";

static CONNECTOR: OnceLock<Connector> = OnceLock::new();

/// Joins the server of a [`Launch`]. It is called on the worker thread and is not to block it.
pub type Connector = fn(Launch);

/// A server to join.
pub struct Launch {
    /// Its name or IP address.
    pub host: String,
    /// Its UDP port.
    pub port: u16,
    /// The ticket for it, if it wants one.
    pub pass: Pass,
    /// What the player is called there.
    pub player: String,
    /// The build of the game, as the name of its build data file.
    pub build: String,
    /// Where to tell how it goes.
    pub report: Report,
}

impl Launch {
    /// The server of the launch file that was `taken`, for a game of `build`.
    pub fn new(taken: LaunchRequest, build: String, report: Report) -> Self {
        Self {
            host: taken.target.host(),
            port: taken.target.port(),
            pass: Pass::new(taken, folder()),
            player: player_name(&Config::default_path(Role::Client)),
            build,
            report,
        }
    }
}

/// The time, as the launch file has it.
pub fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(SystemClock.unix_ms().unsigned_abs())
}

/// The ticket of a launch. When it got too old, the launcher writes the file once more, with another
/// one (launcher.md §9.2).
pub struct Pass {
    launch: LaunchRequest,
    dir: PathBuf,
}

impl Pass {
    /// The ticket of `launch`, whose file was in `dir`.
    pub fn new(launch: LaunchRequest, dir: PathBuf) -> Self {
        Self { launch, dir }
    }

    /// The ticket to show at `now`: `Some(None)` for a server that wants none, and `None` as long as
    /// there is only an old one.
    pub fn ticket(&mut self, now: SystemTime) -> Option<Option<Vec<u8>>> {
        let is_old = |it: &LaunchRequest| {
            it.ticket.is_some()
                && (now.duration_since(it.created_at)).is_ok_and(|age| age >= TICKET_FRESHNESS)
        };
        if is_old(&self.launch) {
            let next = handoff::consume(&self.dir, now).unwrap_or_else(|error| {
                tracing::debug!(%error, "the launch file with the next ticket is refused");
                None
            })?;
            // Another launch is not for this game.
            if next.nonce != self.launch.nonce || is_old(&next) {
                return None;
            }
            self.launch = next;
        }
        let ticket = self.launch.ticket.as_ref();
        Some(ticket.map(|it| it.0.to_vec()))
    }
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
        self.update(|status| (status.server_state, status.last_error) = (state, error));
    }

    /// Changes the status and writes the file.
    pub fn update(&self, change: impl FnOnce(&mut ClientStatus)) {
        let (status, dir) = &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        change(status);
        if let Err(error) = status.write_in(dir) {
            tracing::warn!(%error, "no status file: the launcher hears nothing");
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

/// What the player is called on a server without accounts: `[client] name` in the config file.
pub fn player_name(config_file: &Path) -> String {
    #[derive(Default, serde::Deserialize)]
    #[serde(default)]
    struct Client {
        name: String,
    }
    let client: Client = sixm_common::config::load_section(config_file, "client")
        .inspect_err(|error| tracing::debug!(%error, "no name in the config file"))
        .unwrap_or_default();
    match client.name.trim() {
        "" => "Player".to_owned(),
        name => name.to_owned(),
    }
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
pub fn take(dir: &Path, now: SystemTime, status: &mut ClientStatus) -> Option<LaunchRequest> {
    match handoff::consume(dir, now) {
        Ok(Some(launch)) => {
            tracing::info!("launch file taken: {launch}");
            status.launch_nonce = Some(launch.nonce.to_string());
            status.server_address = Some(launch.target.to_string());
            Some(launch)
        }
        Ok(None) => {
            tracing::info!(dir = %dir.display(), "no launch file: this client joins no server");
            None
        }
        Err(error) => {
            tracing::warn!(%error, "the launch file is refused: this client joins no server");
            let code = match error {
                Error::StaleLaunch { nonce, .. } => {
                    // The launcher takes only a status that answers its launch.
                    status.launch_nonce = Some(nonce.to_string());
                    STALE
                }
                _ => "bad-launch-file",
            };
            status.last_error = Some(ClientError::new(code, &error));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use sixm_layers::status::{self as launcher, ServerState as Seen};
    use sixm_layers::{Channel, ConnectOrigin, Ticket};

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
    fn the_name_of_the_player_comes_from_the_config_file() {
        let name = format!("sixm-host-config-{}.toml", std::process::id());
        let file = std::env::temp_dir().join(name);
        assert_eq!(player_name(&file), "Player");
        for (text, name) in [
            ("[client]\nname = \" Ann \"", "Ann"),
            ("[client]\nname = \"\"", "Player"),
            ("[log]\nconsole = true", "Player"),
        ] {
            std::fs::write(&file, text).expect("config");
            assert_eq!(player_name(&file), name, "{text}");
        }
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn startup_consumes_the_launch_file_before_connecting() {
        let dir = temp_dir("startup");
        let now = SystemTime::now();
        let request = launch(&dir, now);
        let mut status = status();
        let target = take(&dir, now, &mut status).expect("a server").target;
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
    fn an_old_ticket_waits_for_the_next_one_of_the_same_launch() {
        let dir = temp_dir("pass");
        let start = SystemTime::now();
        let after = |secs| start + Duration::from_secs(secs);
        let mut request = launch(&dir, start);
        request.ticket = Some(Ticket([1; 163]));
        let mut none = Pass::new(launch(&dir, start), dir.clone());
        assert_eq!(none.ticket(after(900)), Some(None), "it wants none");

        let mut pass = Pass::new(request.clone(), dir.clone());
        assert_eq!(pass.ticket(after(49)), Some(Some(vec![1; 163])));
        // Without a file, with one that cannot be read, and with the one of another launch.
        std::fs::remove_file(dir.join(handoff::PENDING_FILE)).expect("removed");
        assert_eq!(pass.ticket(after(50)), None);
        std::fs::write(dir.join(handoff::PENDING_FILE), "{").expect("file");
        assert_eq!(pass.ticket(after(50)), None);
        launch(&dir, after(50));
        assert_eq!(pass.ticket(after(50)), None);

        request.created_at = after(50);
        request.ticket = Some(Ticket([2; 163]));
        handoff::write_pending(&request, &dir).expect("the next one");
        for secs in [51, 90] {
            assert_eq!(pass.ticket(after(secs)), Some(Some(vec![2; 163])));
        }
        assert_eq!(pass.ticket(after(101)), None);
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
