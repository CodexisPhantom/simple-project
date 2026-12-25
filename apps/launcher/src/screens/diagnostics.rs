//! Diagnostics: the copies of the client, its status file, and the files of a report.

use sixm_layers::report::Report;
use sixm_layers::shadow::CLIENT_DLL;
use sixm_layers::status::{LoaderState, Phase, ServerState, Status};
use sixm_layers::{ModsFolders, Shadowing};

use crate::ui::{ClientStatus, ModFile, ReportFile};

pub fn copies(found: &[Shadowing], folders: &ModsFolders) -> Vec<ModFile> {
    let target = folders.install.join(CLIENT_DLL);
    let row = |copy: &Shadowing| ModFile {
        path: copy.path.to_string_lossy().as_ref().into(),
        version: version(copy).into(),
        wins: copy.wins,
        installed: copy.path == target,
        ours: copy.is_ours,
    };
    found.iter().map(row).collect()
}

/// The version a copy says it has, or nothing.
pub fn version(copy: &Shadowing) -> String {
    let version = copy.version.as_ref();
    version.map(ToString::to_string).unwrap_or_default()
}

/// The status file in the words it is written in, which is what a report or a question quotes.
pub fn status(status: &Status) -> ClientStatus {
    let build = status.game_build.as_ref();
    let error = status.last_error.as_ref();
    let server = match (&status.server_address, status.server_state) {
        (None, ServerState::None) => String::new(),
        (address, state) => {
            let address = address.as_deref().unwrap_or("?");
            format!("{address}, {}", server_word(state))
        }
    };
    ClientStatus {
        is_there: true,
        phase: phase_word(status.phase).into(),
        loader: loader_word(status.loader_state).into(),
        version: status.dll_version.as_str().into(),
        path: status.dll_path.to_string_lossy().as_ref().into(),
        build: build
            .map(|it| it.image_hash.as_str())
            .unwrap_or_default()
            .into(),
        server: server.into(),
        error: error
            .map(|it| format!("{}: {}", it.code, it.message))
            .unwrap_or_default()
            .into(),
        pid: status.pid.to_string().into(),
    }
}

fn phase_word(phase: Phase) -> &'static str {
    match phase {
        Phase::Loading => "loading",
        Phase::ImageFound => "image_found",
        Phase::GameApiReady => "game_api_ready",
        Phase::InGame => "in_game",
        Phase::ShuttingDown => "shutting_down",
    }
}

fn loader_word(state: LoaderState) -> &'static str {
    match state {
        LoaderState::Initialising => "initialising",
        LoaderState::Initialised => "initialised",
        LoaderState::InertSecondInstance => "inert_second_instance",
        LoaderState::UnsupportedBuild => "unsupported_build",
        LoaderState::ImageNotFound => "image_not_found",
    }
}

fn server_word(state: ServerState) -> &'static str {
    match state {
        ServerState::None => "none",
        ServerState::Connecting => "connecting",
        ServerState::Connected => "connected",
        ServerState::Refused => "refused",
    }
}

pub fn report(report: &Report) -> Vec<ReportFile> {
    let entries = report.entries().iter();
    let row = |entry: &sixm_layers::report::Entry| ReportFile {
        name: entry.name.as_str().into(),
        size: size(entry.size).into(),
    };
    entries.map(row).collect()
}

/// A size for people: two digits are enough to decide with.
pub fn size(bytes: u64) -> String {
    let mut value = bytes as f64;
    for unit in ["B", "kB", "MB"] {
        if value < 1000.0 {
            return match unit {
                "B" => format!("{value} B"),
                _ if value < 10.0 => format!("{value:.1} {unit}"),
                _ => format!("{value:.0} {unit}"),
            };
        }
        value /= 1000.0;
    }
    format!("{value:.1} GB")
}

/// The last `count` lines of a text.
pub fn tail(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(count)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_short() {
        let sizes = [0, 999, 1_000, 14_200, 1_500_000, 2_000_000_000].map(size);
        assert_eq!(
            sizes,
            ["0 B", "999 B", "1.0 kB", "14 kB", "1.5 MB", "2.0 GB"]
        );
    }

    #[test]
    fn the_tail_is_the_end() {
        assert_eq!(tail("a\nb\nc\n", 2), "b\nc");
        assert_eq!(tail("a", 2), "a");
        assert_eq!(tail("", 2), "");
    }

    #[test]
    fn only_the_file_in_its_place_counts_as_installed() {
        let folders = ModsFolders {
            folders: vec!["one".into(), "two".into()],
            install: "two".into(),
            client: Default::default(),
        };
        let copy = |folder: &str, wins| Shadowing {
            path: std::path::Path::new(folder).join(CLIENT_DLL),
            version: None,
            wins,
            is_ours: false,
        };
        let rows = copies(&[copy("one", true), copy("two", false)], &folders);
        assert_eq!(
            (rows[0].installed, rows[0].wins, rows[0].ours),
            (false, true, false)
        );
        assert!(rows[1].installed);
    }
}
