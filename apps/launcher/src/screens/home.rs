//! Home: the five versions that have to fit together (launcher.md §7).
//!
//! Each row says where its version stands next to the one it should be, and no row ever keeps the user
//! from playing: the start itself finds out whether it works.

use sixm_layers::shadow::CLIENT_DLL;
use sixm_layers::status::{LoaderState, ServerState, Status};
use sixm_layers::{ModsFolders, Shadowing};

use crate::screens::diagnostics::version;
use crate::ui::{Verdict, VersionRow, Versions};

const OWN: &str = env!("CARGO_PKG_VERSION");
/// The code of the client for a server that speaks another protocol.
const PROTOCOL: &str = "protocol";
/// Letters of the identity of a game build that are enough to tell two apart.
const BUILD: usize = 12;

/// What is known of the versions. Nothing is, before the first look.
#[derive(Clone, Debug, Default)]
pub struct Known {
    /// The client in its place in the mods folder. An empty one does not say its version.
    pub client: Option<String>,
    /// The mods folder was looked at. Until then a missing client means nothing.
    pub has_looked: bool,
    /// The version of the client in the newest manifest that was accepted.
    pub offered: Option<String>,
    /// The new client is on its way: how much of it is here, of 100.
    pub arriving: Option<u8>,
    /// The oldest launcher that can start that client, if this one is older.
    pub needed_launcher: Option<String>,
    /// The new launcher is on its way, like `arriving`.
    pub launcher_arriving: Option<u8>,
    /// The layer in use.
    pub layer: Option<String>,
    /// Its files are not the ones that were there when the user chose it.
    pub is_layer_changed: bool,
    /// What the client of the last start reported.
    pub status: Option<Status>,
}

pub fn versions(known: &Known) -> Versions {
    let status = known.status.as_ref();
    Versions {
        launcher: match (known.launcher_arriving, &known.needed_launcher) {
            (Some(percent), _) => row(OWN, Verdict::Arriving, &percent.to_string()),
            (None, Some(needed)) => row(OWN, Verdict::NewerAvailable, needed),
            (None, None) => row(OWN, Verdict::Unknown, ""),
        },
        client: client(known),
        layer: match (&known.layer, known.is_layer_changed) {
            (Some(layer), true) => row(layer, Verdict::Differs, ""),
            (layer, _) => row(layer.as_deref().unwrap_or_default(), Verdict::Unknown, ""),
        },
        game: status.map_or_else(not_started, game),
        protocol: status.map_or_else(not_started, protocol),
    }
}

/// The version of the client that the launcher is responsible for, among all copies of it.
pub fn installed(found: &[Shadowing], folders: &ModsFolders) -> Option<String> {
    let target = folders.install.join(CLIENT_DLL);
    found.iter().find(|it| it.path == target).map(version)
}

fn client(known: &Known) -> VersionRow {
    if let Some(percent) = known.arriving {
        let installed = known.client.as_deref().unwrap_or_default();
        return row(installed, Verdict::Arriving, &percent.to_string());
    }
    let Some(installed) = &known.client else {
        let is_open = known.layer.is_some() && !known.has_looked;
        return row(
            "",
            if is_open {
                Verdict::Looking
            } else {
                Verdict::Missing
            },
            "",
        );
    };
    let running = known.status.as_ref().map(|it| it.dll_version.as_str());
    match (&known.offered, running) {
        (Some(offered), _) if offered != installed => {
            row(installed, Verdict::NewerAvailable, offered)
        }
        // What the other rows say is from that version, not from the installed one.
        (_, Some(running)) if running != installed && !installed.is_empty() => {
            row(installed, Verdict::Stale, running)
        }
        (Some(_), _) => row(installed, Verdict::Current, ""),
        (None, _) => row(installed, Verdict::Unknown, ""),
    }
}

fn game(status: &Status) -> VersionRow {
    let hash = status.game_build.as_ref().map_or("", |it| &it.image_hash);
    let hash = hash.strip_prefix("sha256:").unwrap_or(hash);
    let build = hash.get(..BUILD).unwrap_or(hash);
    let verdict = match status.loader_state {
        LoaderState::UnsupportedBuild => Verdict::Unsupported,
        _ => Verdict::Unknown,
    };
    row(build, verdict, "")
}

fn protocol(status: &Status) -> VersionRow {
    let is_refused = status.server_state == ServerState::Refused
        && (status.last_error.as_ref()).is_some_and(|it| it.code.starts_with(PROTOCOL));
    let verdict = if is_refused {
        Verdict::Refused
    } else {
        Verdict::Unknown
    };
    row(&status.protocol_version.to_string(), verdict, "")
}

fn not_started() -> VersionRow {
    row("", Verdict::NotStarted, "")
}

fn row(value: &str, verdict: Verdict, other: &str) -> VersionRow {
    VersionRow {
        value: value.into(),
        other: other.into(),
        verdict,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use sixm_layers::status::{ClientError, GameBuild, Phase};

    use super::*;
    use crate::screens::progress::tests::status;
    use crate::screens::tests::{BIG, click, open, shoot};
    use crate::ui::{LayerState, Screen};

    fn known(client: &str) -> Known {
        Known {
            client: Some(client.to_owned()),
            layer: Some("larp".to_owned()),
            status: Some(status(Phase::InGame, ServerState::Connected)),
            ..Known::default()
        }
    }

    fn is(row: &VersionRow, value: &str, verdict: Verdict, other: &str) {
        assert_eq!(
            (&*row.value, row.verdict, &*row.other),
            (value, verdict, other)
        );
    }

    #[test]
    fn matrix_rows() {
        let rows = versions(&known("0.1.0"));
        is(
            &rows.launcher,
            env!("CARGO_PKG_VERSION"),
            Verdict::Unknown,
            "",
        );
        is(&rows.client, "0.1.0", Verdict::Unknown, "");
        is(&rows.layer, "larp", Verdict::Unknown, "");
        is(&rows.protocol, "1", Verdict::Unknown, "");

        // Not looked yet, and nothing in the mods folder.
        let mut early = known("");
        early.client = None;
        is(&versions(&early).client, "", Verdict::Looking, "");
        early.has_looked = true;
        is(&versions(&early).client, "", Verdict::Missing, "");
        let nothing = Known::default();
        is(&versions(&nothing).client, "", Verdict::Missing, "");

        // The manifest has a newer one.
        let mut old = known("0.1.0");
        old.offered = Some("0.2.0".to_owned());
        is(
            &versions(&old).client,
            "0.1.0",
            Verdict::NewerAvailable,
            "0.2.0",
        );

        // The game still runs the one from before the update.
        let updated = known("0.2.0");
        is(&versions(&updated).client, "0.2.0", Verdict::Stale, "0.1.0");

        // A build that the client does not know.
        let mut other = known("0.1.0");
        let report = other.status.as_mut().expect("a status");
        report.loader_state = LoaderState::UnsupportedBuild;
        report.game_build = Some(GameBuild {
            pe_timestamp: 1,
            image_hash: "sha256:9f2c4b1e77aa00112233".to_owned(),
        });
        is(
            &versions(&other).game,
            "9f2c4b1e77aa",
            Verdict::Unsupported,
            "",
        );

        // A server with another protocol, and one that is full, which is no matter of versions.
        for (code, verdict) in [
            ("protocol", Verdict::Refused),
            ("capacity", Verdict::Unknown),
        ] {
            let mut refused = known("0.1.0");
            let report = refused.status.as_mut().expect("a status");
            report.server_state = ServerState::Refused;
            report.last_error = Some(ClientError {
                code: code.to_owned(),
                message: String::new(),
                resource: None,
                fingerprint: None,
            });
            is(&versions(&refused).protocol, "1", verdict, "");
        }
    }

    #[test]
    fn identical_versions_render_up_to_date() {
        let mut same = known("0.1.0");
        same.offered = Some("0.1.0".to_owned());
        is(&versions(&same).client, "0.1.0", Verdict::Current, "");
    }

    #[test]
    fn missing_status_file_renders_not_started() {
        let mut fresh = known("0.1.0");
        fresh.status = None;
        let rows = versions(&fresh);
        is(&rows.game, "", Verdict::NotStarted, "");
        is(&rows.protocol, "", Verdict::NotStarted, "");
        is(&rows.client, "0.1.0", Verdict::Unknown, "");
    }

    #[test]
    fn a_copy_without_a_version_is_not_another_version() {
        is(&versions(&known("")).client, "", Verdict::Unknown, "");
    }

    #[test]
    fn layer_mismatch_warns_and_keeps_play_enabled() {
        let mut updated = known("0.1.0");
        updated.is_layer_changed = true;
        let rows = versions(&updated);
        is(&rows.layer, "larp", Verdict::Differs, "");

        let (app, window) = open();
        let mut layer = app.get_layer();
        layer.state = LayerState::Updated;
        app.set_layer(layer);
        app.set_versions(rows);
        shoot(&window, "home-updated", BIG);
        let went = Rc::new(RefCell::new(String::new()));
        let heard = Rc::clone(&went);
        app.on_connect(move |address| *heard.borrow_mut() = address.to_string());
        click(&window, 217.0, 434.0);
        assert_eq!(*went.borrow(), "play.vicebeach.net");
    }

    #[test]
    fn an_unknown_build_leads_to_the_report() {
        let (app, window) = open();
        let mut rows = app.get_versions();
        rows.game = row("9f2c4b1e77aa", Verdict::Unsupported, "");
        app.set_versions(rows);
        shoot(&window, "home-unsupported", BIG);
        click(&window, 780.0, 673.0);
        assert_eq!(app.get_screen(), Screen::Diagnostics);
    }
}
