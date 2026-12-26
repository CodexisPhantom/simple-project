//! Your layer: what detection found, as the window shows it.

use std::path::Path;

use sixm_layers::profile::profile;
use sixm_layers::{
    Detection, LayerId, LayerRecord, ModsFolders, Revalidation, SupportState, UnknownReason,
};

use crate::ui::{Candidate, Layer, LayerState};

/// How the layer in the settings stands, after a look at its folder.
pub fn state(record: &LayerRecord, seen: &Revalidation) -> LayerState {
    match seen {
        Revalidation::Changed { now, .. } => match now {
            Detection::Unknown {
                reason: UnknownReason::NoExecutable,
                ..
            } => LayerState::ChosenMissing,
            // An update of a layer is no reason to keep the user from playing, only another layer is.
            Detection::Identified { id, .. } if *id == record.id && is_supported(*id) => {
                LayerState::Updated
            }
            _ => LayerState::Changed,
        },
        Revalidation::Unchanged if is_supported(record.id) => LayerState::Ready,
        Revalidation::Unchanged => LayerState::Unsupported,
    }
}

pub fn is_supported(id: LayerId) -> bool {
    profile(id).support.state == SupportState::Supported
}

pub fn layer(record: &LayerRecord, state: LayerState, folders: Option<&ModsFolders>) -> Layer {
    let profile = profile(record.id);
    Layer {
        state,
        name: profile.display_name.as_str().into(),
        root: text(&record.root),
        mods_folder: folders.map(|it| text(&it.install)).unwrap_or_default(),
        source: profile.source.as_str().into(),
        keeps_no_copies: profile.saves.is_none(),
    }
}

/// One row for each layer a folder can be. A folder with a layer nobody knows has a row without a
/// name, so that the user sees that it was looked at.
pub fn candidates(found: &[Detection]) -> Vec<Candidate> {
    let row = |id: Option<LayerId>, root: &Path| Candidate {
        name: id.map_or("", |id| &profile(id).display_name).into(),
        root: text(root),
        supported: id.is_some_and(is_supported),
    };
    let mut rows = Vec::new();
    for detection in found {
        match detection {
            Detection::Identified { id, root, .. } => rows.push(row(Some(*id), root)),
            Detection::Ambiguous { candidates, root } => {
                rows.extend(candidates.iter().map(|id| row(Some(*id), root)));
            }
            Detection::Unknown { root, .. } => rows.push(row(None, root)),
        }
    }
    rows
}

/// Which layer a row stands for, and whether the user had to say so.
pub fn chosen(found: &[Detection], row: &Candidate) -> Option<(LayerId, bool)> {
    let is_named = |id: &LayerId| profile(*id).display_name == row.name.as_str();
    found.iter().find_map(|detection| match detection {
        Detection::Identified { id, root, .. } if text(root) == row.root && is_named(id) => {
            Some((*id, false))
        }
        Detection::Ambiguous { candidates, root } if text(root) == row.root => candidates
            .iter()
            .find(|it| is_named(it))
            .map(|id| (*id, true)),
        _ => None,
    })
}

fn text(path: &Path) -> slint::SharedString {
    path.to_string_lossy().as_ref().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_fits_two_layers_has_two_rows_and_the_choice_is_the_users() {
        let root = Path::new("larp");
        let found = [Detection::Ambiguous {
            candidates: vec![LayerId::Larp, LayerId::LarpAmd],
            root: root.to_owned(),
        }];
        let rows = candidates(&found);
        let names: Vec<_> = rows.iter().map(|it| &*it.name).collect();
        assert_eq!(names, ["larp", "larp-amd"]);
        assert_eq!(chosen(&found, &rows[1]), Some((LayerId::LarpAmd, true)));
        assert_eq!(chosen(&[], &rows[1]), None, "no longer there");
    }

    #[test]
    fn a_layer_without_a_loader_is_shown_and_not_offered() {
        let unknown = Detection::Unknown {
            root: "somewhere".into(),
            reason: UnknownReason::NoFingerprintMatch,
        };
        let victory = Detection::Ambiguous {
            candidates: vec![LayerId::Victory],
            root: "victory".into(),
        };
        let rows = candidates(&[unknown, victory]);
        assert!(rows.iter().all(|it| !it.supported));
        assert_eq!((&*rows[0].name, &*rows[1].name), ("", "VIctory"));
    }
}
