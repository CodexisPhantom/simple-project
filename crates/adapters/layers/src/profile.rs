//! Embedded `data/layers/*.toml` profiles, strict parsing and validation.
//!
//! The files are compiled into `sixm-layers` with `include_str!` so both the launcher and the
//! in-game host see the same layer facts. An optional override directory (`%LOCALAPPDATA%\SixM\layers`
//! via [`override_dir`]) replaces individual profiles at runtime. Unknown keys are rejected by the
//! serde schema; semantic checks then reject absolute or escaping paths and empty executable lists.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::error::{Error, Result};
use crate::layer::{
    ClientFiles, FolderKind, FolderSpec, GAME_DIR_PLACEHOLDER, GAME_EXE_PLACEHOLDER, LayerId,
    LayerProfile, PROFILE_SCHEMA,
};
use crate::locate::Environment;

/// The shipped profiles, in launcher order.
pub const EMBEDDED_PROFILES: [(&str, &str); 9] = [
    (
        "clancy",
        include_str!("../../../../data/layers/clancy.toml"),
    ),
    (
        "victory-bogdy",
        include_str!("../../../../data/layers/victory-bogdy.toml"),
    ),
    (
        "kelvaroq",
        include_str!("../../../../data/layers/kelvaroq.toml"),
    ),
    (
        "pengvin",
        include_str!("../../../../data/layers/pengvin.toml"),
    ),
    (
        "larp-more-better",
        include_str!("../../../../data/layers/larp-more-better.toml"),
    ),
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
    if mods.folder_env.is_some() && mods.folders.first() != mods.install_folder.as_ref() {
        return Err(invalid(
            id,
            "mods.folder_env stands for the first folder, which must be the install folder",
        ));
    }
    let variables = [&mods.folder_env, &mods.list_env].into_iter().flatten();
    if variables
        .chain(profile.start.env.keys())
        .any(|name| name.trim().is_empty() || name.contains(['=', '\0']))
    {
        return Err(invalid(id, "a variable needs a name"));
    }
    for (name, folder) in &profile.start.env {
        validate_folder(id, &format!("start.env.{name}"), folder)?;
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
        let has = |word: &str| profile.start.args.iter().any(|arg| arg == word);
        let runs_game = match profile.client {
            // Its program is the game, and an argument would be one for the game.
            _ if profile.id == LayerId::LarpMoreBetter => profile.start.args.is_empty(),
            ClientFiles::Dll => has(GAME_EXE_PLACEHOLDER) && (has("--execute") || has("play")),
            ClientFiles::Pengvin => has(GAME_DIR_PLACEHOLDER) && has("run"),
        };
        if !runs_game {
            return Err(invalid(
                id,
                "a profile with mods_loader = true must run the game: `{game_exe}` with `--execute` or `play`, for PengVIn `run` with `{game_dir}`",
            ));
        }
    }
    if let Some(linux) = &profile.linux
        && let Some(script) = &linux.script
    {
        validate_relative_path(id, "linux.script", script, false)?;
        for folder in &linux.folders {
            validate_folder(id, "linux.folders", folder)?;
        }
        let in_layer = |it: &FolderSpec| it.kind != FolderKind::LocalAppData;
        if linux.folders.first() != linux.install_folder.as_ref()
            || !linux.folders.first().is_some_and(in_layer)
        {
            return Err(invalid(
                id,
                "linux.install_folder must be the first of linux.folders, and need no prefix",
            ));
        }
        let names_game = |it: &String| it == GAME_EXE_PLACEHOLDER || it == GAME_DIR_PLACEHOLDER;
        if !linux.args.iter().any(names_game) {
            return Err(invalid(id, "linux.args must name the game"));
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

/// The profile of one layer as a launcher on Linux uses it: with the folders and the start of
/// `[linux]` in the place of the Windows ones. A layer without a script there stays as it is.
pub fn linux_profile(id: LayerId) -> &'static LayerProfile {
    static PROFILES: OnceLock<Vec<LayerProfile>> = OnceLock::new();
    let profiles = PROFILES.get_or_init(|| {
        let adapt = |mut it: LayerProfile| {
            if let Some(linux) = &it.linux
                && linux.script.is_some()
            {
                it.mods.folders = linux.folders.clone();
                it.mods.install_folder = linux.install_folder.clone();
                // The script chooses the folders and the console itself, and takes no list.
                it.mods.list_env = None;
                it.start.script = linux.script.clone();
                it.start.args = linux.args.clone();
                it.start.env.clear();
            }
            it
        };
        all_profiles().iter().cloned().map(adapt).collect()
    });
    profiles
        .iter()
        .find(|it| it.id == id)
        .expect("every layer has a profile")
}

/// The profile of one layer for the system that `env` is of. Only Windows has a folder for the data
/// of programs; without one it is [`linux_profile`].
pub fn profile_for(id: LayerId, env: &Environment) -> &'static LayerProfile {
    match env.local_appdata.as_os_str().is_empty() {
        true => linux_profile(id),
        false => profile(id),
    }
}

/// The shipped profile for one layer.
pub fn profile(id: LayerId) -> &'static LayerProfile {
    embedded_blocking()
        .iter()
        .find(|profile| profile.id == id)
        .expect("every LayerId has an embedded profile")
}

/// The profile override directory under a per-user application data folder (`SixM/layers`).
///
/// Returns `None` when `local_appdata` is empty: an empty value counts as unset, so overrides
/// are never read from a current-directory-relative path.
pub fn override_dir(local_appdata: &Path) -> Option<PathBuf> {
    if local_appdata.as_os_str().is_empty() {
        return None;
    }
    Some(local_appdata.join("SixM").join("layers"))
}

/// Load one profile, preferring `<override_dir>/<id>.toml` over the embedded text.
///
/// An override file is parsed and validated by the same strict schema as the shipped profiles;
/// an invalid override is returned as an error instead of falling back silently.
pub fn load_profile(id: LayerId, override_dir: Option<&Path>) -> Result<LayerProfile> {
    if let Some(dir) = override_dir.filter(|dir| !dir.as_os_str().is_empty()) {
        let path = dir.join(format!("{}.toml", id.as_str()));
        match std::fs::read_to_string(&path) {
            Ok(text) => return parse_profile(id.as_str(), &text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::Io(error)),
        }
    }
    Ok(profile(id).clone())
}

/// Load every layer profile in launcher order, applying the override directory per profile.
pub fn load_profiles(override_dir: Option<&Path>) -> Result<Vec<LayerProfile>> {
    LayerId::ALL
        .into_iter()
        .map(|id| load_profile(id, override_dir))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        EMBEDDED_PROFILES, all_profiles, linux_profile, load_profile, load_profiles, override_dir,
        parse_profile, profile,
    };
    use crate::layer::{
        Evidence, FolderKind, FolderSpec, GAME_EXE_PLACEHOLDER, LayerId, SupportState, TO_MEASURE,
    };
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    fn temp_override_dir() -> PathBuf {
        let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("sixm-layers-profile-{}-{id}", std::process::id()))
    }

    fn shipped(name: &str) -> &'static str {
        let found = EMBEDDED_PROFILES.iter().find(|(it, _)| *it == name);
        found.expect("a shipped profile").1
    }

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
        let text = shipped("larp");
        let with_unknown = format!("{text}\nunknown_field = true\n");
        assert!(parse_profile("larp", &with_unknown).is_err());
    }

    #[test]
    fn every_shipped_fingerprint_fact_is_measured() {
        for profile in all_profiles() {
            // Its program is made on the computer of the player: only the game can tell.
            if profile.id == LayerId::LarpMoreBetter {
                continue;
            }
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
    fn release_profile_matches_larp_amd_folder_order() {
        let release = profile(LayerId::LarpAmd);
        let expected = vec![
            FolderSpec {
                kind: FolderKind::Root,
                suffix: "mods".to_owned(),
            },
            FolderSpec {
                kind: FolderKind::ExeDir,
                suffix: "mods".to_owned(),
            },
            FolderSpec {
                kind: FolderKind::LocalAppData,
                suffix: "larp/mods".to_owned(),
            },
        ];
        assert_eq!(release.mods.folders, expected);
        assert_eq!(profile(LayerId::Larp).mods.folders, expected);
        assert_eq!(release.mods.install_folder.as_ref(), Some(&expected[2]));
        assert_eq!(
            profile(LayerId::Revictory).mods.folders,
            vec![
                FolderSpec {
                    kind: FolderKind::ExeDirParent,
                    suffix: "mods".to_owned(),
                },
                FolderSpec {
                    kind: FolderKind::ExeDir,
                    suffix: "mods".to_owned(),
                },
                FolderSpec {
                    kind: FolderKind::LocalAppData,
                    suffix: "larp/mods".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn override_dir_requires_non_empty_local_appdata() {
        let local = PathBuf::from("local-app-data");
        assert_eq!(
            override_dir(&local),
            Some(local.join("SixM").join("layers"))
        );
        assert_eq!(override_dir(Path::new("")), None);
    }

    #[test]
    fn override_directory_wins() {
        let dir = temp_override_dir();
        std::fs::create_dir_all(&dir).expect("create override directory");
        let text = shipped("larp");
        let override_text = text.replace(
            "display_name = \"larp\"",
            "display_name = \"larp override\"",
        );
        assert_ne!(override_text, text);
        std::fs::write(dir.join("larp.toml"), &override_text).expect("write override");

        let loaded = load_profile(LayerId::Larp, Some(&dir)).expect("load override");
        assert_eq!(
            loaded,
            parse_profile("larp", &override_text).expect("parse override")
        );
        assert_ne!(loaded, profile(LayerId::Larp).clone());
        assert_eq!(loaded.display_name, "larp override");

        let untouched = load_profile(LayerId::LarpAmd, Some(&dir)).expect("load embedded");
        assert_eq!(untouched, profile(LayerId::LarpAmd).clone());
        let all = load_profiles(Some(&dir)).expect("load all profiles");
        assert_eq!(all.len(), LayerId::ALL.len());
        let of = |id| all.iter().find(|it| it.id == id);
        assert_eq!(of(LayerId::Larp), Some(&loaded));
        assert_eq!(of(LayerId::LarpAmd), Some(&untouched));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_override_is_an_error_not_a_fallback() {
        let dir = temp_override_dir();
        std::fs::create_dir_all(&dir).expect("create override directory");
        let text = shipped("larp");
        let invalid = format!("{text}\nunknown_field = true\n");
        std::fs::write(dir.join("larp.toml"), invalid).expect("write invalid override");
        let error = load_profile(LayerId::Larp, Some(&dir)).expect_err("invalid override");
        assert!(error.to_string().contains("larp"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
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
    fn current_layers_read_their_folders_in_their_order() {
        let folders = |id| {
            let folders = &profile(id).mods.folders;
            folders
                .iter()
                .map(|it| (it.kind, it.suffix.as_str()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            folders(LayerId::Clancy),
            [
                (FolderKind::Root, "mods"),
                (FolderKind::ExeDir, "mods"),
                (FolderKind::LocalAppData, "clancy/mods"),
            ]
        );
        assert_eq!(
            folders(LayerId::VictoryBogdy),
            [
                (FolderKind::LocalAppData, "SixM/mods/victory-bogdy"),
                (FolderKind::ExeDir, "mods"),
            ]
        );
        assert_eq!(
            folders(LayerId::Kelvaroq),
            [(FolderKind::LocalAppData, "Kelvaroq/mods")]
        );
        assert_eq!(
            folders(LayerId::LarpMoreBetter),
            [
                (FolderKind::ExeDirParent, "mods"),
                (FolderKind::ExeDir, "mods"),
                (FolderKind::LocalAppData, "larp/mods"),
            ]
        );
    }

    #[test]
    fn start_variables_are_checked() {
        let text = shipped("victory-bogdy");
        assert!(parse_profile("victory-bogdy", text).is_ok());
        for (from, to) in [
            // Its folder is not the one the client goes into.
            (
                r#"install_folder = { kind = "local_appdata", suffix = "SixM/mods/victory-bogdy" }"#,
                r#"install_folder = { kind = "exe_dir", suffix = "mods" }"#,
            ),
            (r#"folder_env = "BOGDY_MODS_DIR""#, r#"folder_env = "A=B""#),
            (r#"suffix = "VIctoryBogdy/data""#, r#"suffix = "../data""#),
        ] {
            let changed = text.replace(from, to);
            assert_ne!(changed, text, "{from}");
            assert!(parse_profile("victory-bogdy", &changed).is_err(), "{to}");
        }
    }

    #[test]
    fn unmeasured_loader_log_uses_the_marker() {
        let revictory = profile(LayerId::Revictory);
        assert_eq!(revictory.mods.loader_log.as_deref(), Some(TO_MEASURE));
        let larp = profile(LayerId::Larp);
        assert_eq!(larp.mods.loader_log.as_deref(), Some("play.log"));
    }

    #[test]
    fn on_linux_the_layers_start_with_their_scripts() {
        let script = |id| linux_profile(id).start.script.as_deref();
        assert_eq!(script(LayerId::Clancy), Some("linux/run.sh"));
        assert_eq!(script(LayerId::VictoryBogdy), Some("linux/play.sh"));
        let clancy = linux_profile(LayerId::Clancy);
        assert_eq!(
            clancy.mods.install_folder.as_ref().map(|it| it.kind),
            Some(FolderKind::Root)
        );
        assert!(clancy.start.env.is_empty(), "the script sets the folders");
        // No script: the launcher says there is no Linux version, or goes on as before.
        for id in [LayerId::Kelvaroq, LayerId::Larp] {
            assert_eq!(linux_profile(id), profile(id), "{id}");
        }
        assert!(profile(LayerId::Kelvaroq).linux.is_some());
        assert!(profile(LayerId::Larp).linux.is_none());
    }
}
