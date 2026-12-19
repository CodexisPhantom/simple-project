//! Embedded `data/layers/*.toml` profiles, strict parsing and validation.
//!
//! The four files are compiled into `sixm-layers` with `include_str!` so both the launcher and the
//! in-game host see the same layer facts without touching the filesystem at runtime. Unknown keys are
//! rejected by the serde schema; semantic checks then reject absolute or escaping paths and empty
//! executable lists.

use std::path::Path;
use std::sync::OnceLock;

use crate::error::{Error, Result};
use crate::layer::{FolderSpec, GAME_EXE_PLACEHOLDER, LayerId, LayerProfile, PROFILE_SCHEMA};

/// The shipped profiles, in launcher order.
pub const EMBEDDED_PROFILES: [(&str, &str); 4] = [
    ("larp", include_str!("../../../../data/layers/larp.toml")),
    (
        "larp-amd",
        include_str!("../../../../data/layers/larp-amd.toml"),
    ),
    (
        "revictory",
        include_str!("../../../../data/layers/revictory.toml"),
    ),
    (
        "victory",
        include_str!("../../../../data/layers/victory.toml"),
    ),
];

/// Parse one profile from TOML text and validate it.
///
/// `name` is used in error messages; the parsed profile's own `id` must still match it.
pub fn parse_profile(name: &str, text: &str) -> Result<LayerProfile> {
    let profile: LayerProfile = toml::from_str(text).map_err(|source| Error::ProfileParse {
        profile: name.to_owned(),
        source,
    })?;
    validate_profile(&profile, name)?;
    Ok(profile)
}

fn invalid(profile: &str, message: impl Into<String>) -> Error {
    Error::ProfileInvalid {
        profile: profile.to_owned(),
        message: message.into(),
    }
}

fn validate_relative_path(
    profile: &str,
    field: &str,
    value: &str,
    allow_empty: bool,
) -> Result<()> {
    if value.is_empty() {
        return if allow_empty {
            Ok(())
        } else {
            Err(invalid(profile, format!("{field} must not be empty")))
        };
    }
    if value.starts_with('/') || value.starts_with('\\') || Path::new(value).is_absolute() {
        return Err(invalid(
            profile,
            format!("{field} `{value}` must be a relative path"),
        ));
    }
    for component in value.split(['/', '\\']) {
        if component == ".." || component.is_empty() {
            return Err(invalid(
                profile,
                format!("{field} `{value}` must not contain `..` or empty components"),
            ));
        }
    }
    Ok(())
}

fn validate_folder(profile: &str, field: &str, folder: &FolderSpec) -> Result<()> {
    let suffix = folder.suffix.trim();
    if suffix.is_empty() {
        return Err(invalid(
            profile,
            format!("{field}.suffix must not be empty"),
        ));
    }
    for component in folder.suffix.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return Err(invalid(
                profile,
                format!(
                    "{field}.suffix `{}` must be a clean slash-separated relative path",
                    folder.suffix
                ),
            ));
        }
    }
    validate_relative_path(profile, field, &folder.suffix, false)
}

fn validate_profile(profile: &LayerProfile, name_hint: &str) -> Result<()> {
    let id = profile.id.as_str();
    if profile.schema != PROFILE_SCHEMA {
        return Err(invalid(
            id,
            format!(
                "schema {} is not supported (expected {PROFILE_SCHEMA})",
                profile.schema
            ),
        ));
    }
    if id != name_hint {
        return Err(invalid(
            name_hint,
            format!("profile id `{id}` does not match its file name"),
        ));
    }
    if profile.display_name.trim().is_empty() {
        return Err(invalid(id, "display_name must not be empty"));
    }
    if profile.source.trim().is_empty() {
        return Err(invalid(id, "source must not be empty"));
    }
    if profile.executables.names.is_empty() {
        return Err(invalid(id, "executables.names must not be empty"));
    }
    if profile.executables.process_names.is_empty() {
        return Err(invalid(id, "executables.process_names must not be empty"));
    }
    if profile.executables.dirs.is_empty() {
        return Err(invalid(id, "executables.dirs must not be empty"));
    }
    for name in &profile.executables.names {
        validate_relative_path(id, "executables.names", name, false)?;
    }
    for dir in &profile.executables.dirs {
        validate_relative_path(id, "executables.dirs", dir, true)?;
    }

    let fingerprint = &profile.fingerprint;
    for path in fingerprint
        .files_any
        .iter()
        .chain(&fingerprint.files_none)
        .chain(&fingerprint.dirs_any)
    {
        validate_relative_path(id, "fingerprint", path, false)?;
    }

    let mods = &profile.mods;
    if profile.capabilities.mods_loader && mods.folders.is_empty() {
        return Err(invalid(
            id,
            "a profile with mods_loader = true must declare at least one mods folder",
        ));
    }
    for (index, folder) in mods.folders.iter().enumerate() {
        validate_folder(id, &format!("mods.folders[{index}]"), folder)?;
    }
    if let Some(install_folder) = &mods.install_folder {
        validate_folder(id, "mods.install_folder", install_folder)?;
    }
    if let Some(disable_env) = &mods.disable_env
        && (disable_env.name.trim().is_empty() || disable_env.value.is_empty())
    {
        return Err(invalid(
            id,
            "mods.disable_env must name a variable and a value",
        ));
    }

    if profile.capabilities.mods_loader {
        if mods.install_folder.is_none() {
            return Err(invalid(
                id,
                "a profile with mods_loader = true must declare mods.install_folder",
            ));
        }
        if !profile
            .start
            .args
            .contains(&GAME_EXE_PLACEHOLDER.to_owned())
            || !profile.start.args.iter().any(|arg| arg == "--execute")
        {
            return Err(invalid(
                id,
                "a profile with mods_loader = true must start with `{game_exe}` and `--execute`",
            ));
        }
    }
    if profile.support.state == crate::layer::SupportState::Unsupported
        && profile
            .support
            .reason
            .as_deref()
            .unwrap_or("")
            .trim()
            .is_empty()
    {
        return Err(invalid(id, "an unsupported profile must carry a reason"));
    }
    Ok(())
}

fn embedded_blocking() -> &'static [LayerProfile] {
    static PROFILES: OnceLock<Vec<LayerProfile>> = OnceLock::new();
    PROFILES.get_or_init(|| {
        EMBEDDED_PROFILES
            .iter()
            .map(|(name, text)| {
                parse_profile(name, text).unwrap_or_else(|error| {
                    panic!("embedded layer profile `{name}` is invalid: {error}")
                })
            })
            .collect()
    })
}

/// Every shipped layer profile, in launcher order.
pub fn all_profiles() -> &'static [LayerProfile] {
    embedded_blocking()
}

/// The shipped profile for one layer.
pub fn profile(id: LayerId) -> &'static LayerProfile {
    embedded_blocking()
        .iter()
        .find(|profile| profile.id == id)
        .expect("every LayerId has an embedded profile")
}

#[cfg(test)]
mod tests {
    use super::{EMBEDDED_PROFILES, all_profiles, parse_profile, profile};
    use crate::layer::{
        Evidence, FolderKind, GAME_EXE_PLACEHOLDER, LayerId, SupportState, TO_MEASURE,
    };

    #[test]
    fn parses_every_shipped_profile() {
        let profiles = all_profiles();
        assert_eq!(profiles.len(), EMBEDDED_PROFILES.len());
        for (name, text) in EMBEDDED_PROFILES {
            let parsed = parse_profile(name, text)
                .unwrap_or_else(|error| panic!("shipped profile `{name}` must parse: {error}"));
            assert_eq!(parsed.id.as_str(), name);
            assert_eq!(profile(parsed.id), &parsed);
            assert_eq!(parsed.schema, crate::layer::PROFILE_SCHEMA);
        }
        let ids: Vec<_> = profiles.iter().map(|profile| profile.id).collect();
        assert_eq!(ids, LayerId::ALL);
    }

    #[test]
    fn unknown_field_is_rejected() {
        let (_, text) = EMBEDDED_PROFILES[0];
        let with_unknown = format!("{text}\nunknown_field = true\n");
        assert!(parse_profile("larp", &with_unknown).is_err());
    }

    #[test]
    fn every_shipped_fingerprint_fact_is_measured() {
        for profile in all_profiles() {
            assert_ne!(
                profile.fingerprint.version_resource,
                Evidence::ToMeasure,
                "{} version resource evidence must be recorded",
                profile.id
            );
        }
    }

    #[test]
    fn supported_profiles_use_the_observed_argv() {
        for id in [LayerId::Larp, LayerId::LarpAmd, LayerId::Revictory] {
            let profile = profile(id);
            assert_eq!(
                profile.start.args,
                vec![
                    "run".to_owned(),
                    GAME_EXE_PLACEHOLDER.to_owned(),
                    "--execute".to_owned()
                ]
            );
            assert_eq!(profile.start.cwd, "root");
            assert!(profile.capabilities.mods_loader);
            assert_eq!(profile.support.state, SupportState::Supported);
        }
    }

    #[test]
    fn shipped_profiles_match_the_observed_folder_order() {
        let larp = profile(LayerId::Larp);
        let larp_amds = profile(LayerId::LarpAmd);
        assert_eq!(
            larp.mods
                .folders
                .iter()
                .map(|folder| folder.kind)
                .collect::<Vec<_>>(),
            vec![
                FolderKind::Root,
                FolderKind::ExeDir,
                FolderKind::LocalAppData
            ]
        );
        assert_eq!(larp.mods.folders, larp_amds.mods.folders);
        let revictory = profile(LayerId::Revictory);
        assert_eq!(
            revictory
                .mods
                .folders
                .iter()
                .map(|folder| folder.kind)
                .collect::<Vec<_>>(),
            vec![
                FolderKind::ExeDirParent,
                FolderKind::ExeDir,
                FolderKind::LocalAppData
            ]
        );
    }

    #[test]
    fn victory_is_unsupported_and_has_no_loader() {
        let victory = profile(LayerId::Victory);
        assert_eq!(victory.support.state, SupportState::Unsupported);
        assert!(victory.support.reason.is_some());
        assert!(!victory.capabilities.mods_loader);
        assert!(victory.mods.folders.is_empty());
        assert!(victory.mods.install_folder.is_none());
        assert!(victory.start.args.is_empty());
    }

    #[test]
    fn unmeasured_loader_log_uses_the_marker() {
        let revictory = profile(LayerId::Revictory);
        assert_eq!(revictory.mods.loader_log.as_deref(), Some(TO_MEASURE));
        let larp = profile(LayerId::Larp);
        assert_eq!(larp.mods.loader_log.as_deref(), Some("play.log"));
    }
}
