//! Home: the last server, the favourites, and the five versions that have to fit together.

use sixm_layers::shadow::CLIENT_DLL;
use sixm_layers::{ModsFolders, Shadowing};

use crate::screens::diagnostics::version;
use crate::ui::{Verdict, VersionRow, Versions};

fn row(value: impl Into<slint::SharedString>, verdict: Verdict) -> VersionRow {
    VersionRow {
        value: value.into(),
        other: slint::SharedString::new(),
        verdict,
    }
}

/// The versions before anything is known of a layer or a game.
pub fn versions() -> Versions {
    Versions {
        launcher: row(env!("CARGO_PKG_VERSION"), Verdict::Unknown),
        client: row("", Verdict::Missing),
        layer: row("", Verdict::Unknown),
        game: row("", Verdict::Unknown),
        protocol: row("", Verdict::Unknown),
    }
}

/// The client that the launcher is responsible for, among all copies of it.
pub fn client(found: &[Shadowing], folders: &ModsFolders) -> VersionRow {
    let target = folders.install.join(CLIENT_DLL);
    match found.iter().find(|it| it.path == target) {
        Some(copy) => row(version(copy), Verdict::Unknown),
        None => row("", Verdict::Missing),
    }
}
