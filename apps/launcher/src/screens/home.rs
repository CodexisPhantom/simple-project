//! Home: the last server, the favourites, and the five versions that have to fit together.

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
