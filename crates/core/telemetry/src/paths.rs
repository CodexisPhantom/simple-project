//! The diagnostic path tree of observability.md §2.3.
//!
//! ```text
//! <root>\                       (Windows: %LOCALAPPDATA%\SixM)
//!   logs\<role>\                (Linux: $XDG_STATE_HOME/sixm, fallback ~/.local/state/sixm)
//!   dumps\<role>-<pid>-<start-unix>.{txt,dmp}
//!   status\
//!   launch\
//!   sessions\<session-id>\
//! ```
//!
//! Signatures follow the issue specs (`data_dir(role)` per M0-002,
//! `dump_dir(role)` per M0-010, `status_dir()` per launcher.md §9.2);
//! resulting paths follow the §2.3 tree: `dumps\` is flat with the role in
//! the file name, like the launcher's export root.
//!
//! Pure functions of the role and the environment: nothing here creates a
//! directory. Rust std has no directories API, so the root is read from
//! `LOCALAPPDATA`, then `XDG_STATE_HOME`, then `HOME`. The lookup stays in
//! [`state_root`] so the open Proton question (observability.md P7, row 5)
//! touches one function.

use std::ffi::OsStr;
use std::path::PathBuf;

/// Which binary's artefacts a path belongs to (observability.md §2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    /// `sixm-client`, the DLL inside the game process.
    Client,
    /// `sixm-server`, the dedicated server.
    Server,
    /// `sixm-bot`, the headless test/load client.
    Bot,
    /// `sixm-launcher`, the installer and process starter.
    Launcher,
    /// `sixm-services`, the central services.
    Services,
}

impl Role {
    /// The lowercase name used in `logs/<role>/` and in artefact file names
    /// (`role=client`, `dumps/client-<pid>-<start>.txt`).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Client => "client",
            Self::Server => "server",
            Self::Bot => "bot",
            Self::Launcher => "launcher",
            Self::Services => "services",
        }
    }
}

/// The per-user SixM root holding `config.toml` and the tree below.
///
/// The `role` parameter matches the `data_dir(role)` signature the specs
/// consume (M0-002 reads `data_dir(role)/config.toml`), but the role does
/// not appear in the path: the root is shared by every binary. The §2.3
/// tree has no per-role root segment, and `config.toml` is one shared
/// file (`%LOCALAPPDATA%\SixM\config.toml`, M0-002), so every role returns
/// the same root.
pub fn data_dir(_role: Role) -> PathBuf {
    state_root()
}

/// `<root>/logs/<role>/`, one directory per binary role.
pub fn log_dir(role: Role) -> PathBuf {
    data_dir(role).join("logs").join(role.as_str())
}

/// `<root>/dumps/`, the flat directory shared by every binary role
/// (observability.md §2.3). The role is carried by the artefact file name
/// (`dumps/<role>-<pid>-<start-unix>.txt`) via [`crash_record_path`].
///
/// The signature keeps the `role` parameter for callers and future
/// role-specific overrides, but every role returns the same directory: the
/// launcher's export reads one flat `dumps\` folder for the newest records
/// and dumps, and the role in the directory name would nest them one level
/// away from the documented tree.
pub fn dump_dir(_role: Role) -> PathBuf {
    state_root().join("dumps")
}

/// The §2.3 artefact name inside [`dump_dir`]: `<role>-<pid>-<start-unix>.<ext>`.
pub fn dump_file_name(role: Role, pid: u32, start_unix: u64, extension: &str) -> String {
    format!("{}-{}-{}.{}", role.as_str(), pid, start_unix, extension)
}

/// `<root>/dumps/<role>-<pid>-<start-unix>.txt`, the panic/crash record path.
pub fn crash_record_path(role: Role, pid: u32, start_unix: u64) -> PathBuf {
    dump_dir(role).join(dump_file_name(role, pid, start_unix, "txt"))
}

/// `<root>/status/`, holding the client status file. Takes no role: the
/// specs write `status_dir()` (launcher.md §9.2, M5-006) and §2.3 defines
/// one shared `status\` directory.
pub fn status_dir() -> PathBuf {
    // No role in this signature, so join onto the root directly instead of
    // passing an arbitrary role through `data_dir`.
    state_root().join("status")
}

/// `<root>/launch/`, holding the file by which the launcher tells the client
/// which server to join (launcher.md §9.2). Takes no role, like
/// [`status_dir`]: one side writes there and the other reads.
pub fn launch_dir() -> PathBuf {
    state_root().join("launch")
}

/// `<root>/servers.txt`, the keys of the servers the user trusts (security.md §7.3). The launcher
/// writes it once the user has confirmed a key, and the client goes by it.
pub fn known_servers_file() -> PathBuf {
    state_root().join("servers.txt")
}

/// `<root>/sessions/<session-id>/`, holding that session's position logs and
/// recordings. The id is rendered in decimal. Takes no role: §2.3 defines
/// `sessions\<session-id>\` and M4-012 consumes `session_dir` for that
/// path.
pub fn session_dir(session_id: u64) -> PathBuf {
    state_root().join("sessions").join(session_id.to_string())
}

/// The one environment lookup. Empty values count as unset: an empty
/// `LOCALAPPDATA` must not produce a relative `SixM` root.
fn state_root() -> PathBuf {
    state_root_from(
        std::env::var_os("LOCALAPPDATA").as_deref(),
        std::env::var_os("XDG_STATE_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

fn state_root_from(
    localappdata: Option<&OsStr>,
    xdg_state_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> PathBuf {
    if let Some(root) = non_empty(localappdata) {
        return root.join("SixM");
    }
    if let Some(root) = non_empty(xdg_state_home) {
        return root.join("sixm");
    }
    if let Some(root) = non_empty(home) {
        return root.join(".local").join("state").join("sixm");
    }
    // No variable set at all: stay relative instead of panicking. Logging
    // init degrades to console-only when the directory is not writable
    // (observability.md P4 flow 5); it never needs an error from here.
    PathBuf::from(".local").join("state").join("sixm")
}

fn non_empty(value: Option<&OsStr>) -> Option<PathBuf> {
    value.filter(|value| !value.is_empty()).map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::{
        Role, crash_record_path, data_dir, dump_dir, dump_file_name, launch_dir, log_dir,
        session_dir, state_root_from, status_dir,
    };
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};

    // The env tests call `state_root_from` with the values as arguments
    // instead of mutating the process environment (which is unsafe in
    // edition 2024 and races parallel tests). Each case sets one variable.

    #[test]
    fn windows_root_is_localappdata() {
        let root = state_root_from(
            Some(OsStr::new(r"C:\Users\u\AppData\Local")),
            Some(OsStr::new("/xdg-state")),
            Some(OsStr::new("/home/u")),
        );
        assert_eq!(root, Path::new(r"C:\Users\u\AppData\Local").join("SixM"));

        // An empty LOCALAPPDATA counts as unset and falls through.
        let root = state_root_from(
            Some(OsStr::new("")),
            Some(OsStr::new("/xdg-state")),
            Some(OsStr::new("/home/u")),
        );
        assert_eq!(root, Path::new("/xdg-state").join("sixm"));
    }

    #[test]
    fn linux_fallback_is_the_state_home() {
        // XDG_STATE_HOME set: <xdg>/sixm, HOME ignored.
        let root = state_root_from(
            None,
            Some(OsStr::new("/xdg-state")),
            Some(OsStr::new("/home/u")),
        );
        assert_eq!(root, Path::new("/xdg-state").join("sixm"));

        // Neither LOCALAPPDATA nor XDG_STATE_HOME: ~/.local/state/sixm.
        let root = state_root_from(None, None, Some(OsStr::new("/home/u")));
        assert_eq!(
            root,
            Path::new("/home/u")
                .join(".local")
                .join("state")
                .join("sixm")
        );

        // Nothing set: the same path, relative.
        let root = state_root_from(None, None, None);
        assert_eq!(root, PathBuf::from(".local").join("state").join("sixm"));
    }

    #[test]
    fn launch_dir_sits_next_to_status_dir() {
        assert_eq!(launch_dir().parent(), status_dir().parent());
        assert_eq!(launch_dir(), data_dir(Role::Launcher).join("launch"));
    }

    #[test]
    fn role_subdirectories() {
        let root = data_dir(Role::Client);
        // The root is shared: `data_dir` takes a role (M0-002) but every
        // role returns the same §2.3 root, so `config.toml` stays one
        // shared file at `<root>/config.toml`.
        assert_eq!(data_dir(Role::Server), root);
        assert_eq!(data_dir(Role::Bot), root);
        assert_eq!(log_dir(Role::Client), root.join("logs").join("client"));
        assert_eq!(log_dir(Role::Server), root.join("logs").join("server"));
        assert_eq!(log_dir(Role::Bot), root.join("logs").join("bot"));
        assert_eq!(log_dir(Role::Launcher), root.join("logs").join("launcher"));
        assert_eq!(log_dir(Role::Services), root.join("logs").join("services"));
        assert_eq!(dump_dir(Role::Client), root.join("dumps"));
        assert_eq!(dump_dir(Role::Server), root.join("dumps"));
        assert_eq!(dump_dir(Role::Bot), root.join("dumps"));
        assert_eq!(dump_dir(Role::Launcher), root.join("dumps"));
        assert_eq!(dump_dir(Role::Services), root.join("dumps"));
        assert_eq!(
            dump_file_name(Role::Server, 123, 1_767_225_600, "txt"),
            "server-123-1767225600.txt"
        );
        assert_eq!(
            crash_record_path(Role::Server, 123, 1_767_225_600),
            root.join("dumps").join("server-123-1767225600.txt")
        );
        assert_eq!(status_dir(), root.join("status"));
        assert_eq!(session_dir(42), root.join("sessions").join("42"));
    }
}
