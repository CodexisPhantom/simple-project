//! Progress: how far a start is, from what the client reports.

use std::path::Path;

use sixm_layers::status::{Phase, ServerState, Status};
use sixm_layers::{ConnectTarget, Outcome};

use crate::ui::{Leg, Problem};

/// The codes of the client for which the server is not to blame (launcher.md §9.2).
const NO_CONNECTION: [&str; 9] = [
    "no-answer",
    "unknown-host",
    "connection-lost",
    "ended",
    "known-servers",
    "bad-certificate",
    "not-connected",
    "stale-launch",
    "bad-launch-file",
];

/// Where a start is that has not failed. Without a report the layer is still loading its mods.
pub fn leg(status: Option<&Status>) -> Leg {
    let Some(status) = status else {
        return Leg::Client;
    };
    if status.server_state == ServerState::Connected {
        return Leg::Arrived;
    }
    match status.phase {
        Phase::Loading | Phase::ImageFound => Leg::Game,
        Phase::GameApiReady | Phase::InGame | Phase::ShuttingDown => Leg::Server,
    }
}

/// How the window explains an [`Outcome`] that is a failure: the problem, what it is about, and the
/// facts. `None` for the others.
pub fn failure(outcome: &Outcome, target: &ConnectTarget) -> Option<(Problem, String, String)> {
    let nothing = String::new;
    let path = |path: &Path| path.display().to_string();
    Some(match outcome {
        Outcome::Waiting
        | Outcome::Runs
        | Outcome::OtherVersion { .. }
        | Outcome::NewServer { .. }
        | Outcome::TicketExpired => return None,
        Outcome::Shadowed { loaded, installed } => {
            let details = format!("{}\n{}", path(loaded), path(installed));
            (Problem::OtherCopy, nothing(), details)
        }
        Outcome::SecondInstance => (Problem::SecondCopy, nothing(), nothing()),
        // The wiring adds what it knows of the layer.
        Outcome::DidNotLoad => (Problem::DidNotLoad, nothing(), nothing()),
        Outcome::UnsupportedBuild { build } => {
            let build = build.as_ref().map(|it| {
                let (time, hash) = (it.pe_timestamp, &it.image_hash);
                format!("build {time:#x}, {hash}")
            });
            (Problem::UnknownBuild, nothing(), build.unwrap_or_default())
        }
        Outcome::ImageNotFound => (Problem::NoImage, nothing(), nothing()),
        Outcome::Refused { reason } => {
            let problem = match reason.as_ref().map(|it| it.code.as_str()) {
                Some("changed-server") => Problem::ChangedServer,
                // The mod of PengVIn was loaded too long after the start.
                Some("launch-too-old") => Problem::LaunchTooOld,
                Some(code) if NO_CONNECTION.contains(&code) => Problem::NoConnection,
                _ => Problem::Refused,
            };
            let reason = reason.as_ref().map(|it| it.message.clone());
            (problem, target.host(), reason.unwrap_or_default())
        }
    })
}

#[cfg(test)]
pub mod tests {
    use sixm_layers::status::{ClientError, GameBuild, LoaderState, STATUS_SCHEMA};

    use super::*;

    /// What a client that is fine reports.
    pub fn status(phase: Phase, server_state: ServerState) -> Status {
        Status {
            schema: STATUS_SCHEMA,
            phase,
            loader_state: LoaderState::Initialised,
            pid: 1,
            written_unix_ms: 0,
            dll_path: "sixm-client.dll".into(),
            dll_version: "0.1.0".to_owned(),
            commit: None,
            host_profile: "larp".to_owned(),
            game_build: None,
            protocol_version: 1,
            launch_nonce: None,
            server_address: None,
            server_state,
            last_error: None,
        }
    }

    #[test]
    fn the_way_only_goes_forward() {
        use {Phase::*, ServerState as Server};
        let legs = [
            (Loading, Server::None, Leg::Game),
            (ImageFound, Server::None, Leg::Game),
            (GameApiReady, Server::None, Leg::Server),
            (GameApiReady, Server::Connecting, Leg::Server),
            (InGame, Server::Connecting, Leg::Server),
            (InGame, Server::Connected, Leg::Arrived),
        ];
        assert_eq!(leg(None), Leg::Client);
        for (phase, server, expected) in legs {
            assert_eq!(leg(Some(&status(phase, server))), expected, "{phase:?}");
        }
    }

    #[test]
    fn every_failure_has_its_own_explanation() {
        let target = "play.example.net:7".parse().expect("an address");
        let build = GameBuild {
            pe_timestamp: 0x65f0,
            image_hash: "9f2c".to_owned(),
        };
        let reason = ClientError {
            code: "protocol-version".to_owned(),
            message: "the server speaks 8".to_owned(),
            resource: None,
            fingerprint: None,
        };
        let because = |code: &str| {
            let code = code.to_owned();
            let reason = ClientError {
                code,
                ..reason.clone()
            };
            Outcome::Refused {
                reason: Some(reason),
            }
        };
        let failures = [
            (Outcome::DidNotLoad, Problem::DidNotLoad, "", ""),
            (Outcome::SecondInstance, Problem::SecondCopy, "", ""),
            (Outcome::ImageNotFound, Problem::NoImage, "", ""),
            (
                because("no-answer"),
                Problem::NoConnection,
                "play.example.net",
                "the server speaks 8",
            ),
            (
                because("changed-server"),
                Problem::ChangedServer,
                "play.example.net",
                "the server speaks 8",
            ),
            (
                Outcome::UnsupportedBuild { build: Some(build) },
                Problem::UnknownBuild,
                "",
                "build 0x65f0, 9f2c",
            ),
            (
                Outcome::Refused {
                    reason: Some(reason.clone()),
                },
                Problem::Refused,
                "play.example.net",
                "the server speaks 8",
            ),
            (
                Outcome::Shadowed {
                    loaded: "one".into(),
                    installed: "two".into(),
                },
                Problem::OtherCopy,
                "",
                "one\ntwo",
            ),
        ];
        for (outcome, problem, subject, details) in failures {
            assert!(outcome.is_failure());
            let expected = (problem, subject.to_owned(), details.to_owned());
            assert_eq!(failure(&outcome, &target), Some(expected));
        }
        for outcome in [Outcome::Waiting, Outcome::Runs] {
            assert_eq!(failure(&outcome, &target), None);
        }
    }
}
