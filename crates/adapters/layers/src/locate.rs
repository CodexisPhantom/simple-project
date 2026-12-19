//! Folder resolution: injected [`Environment`] + layer root -> [`ModsFolders`] and executable
//! candidates.
//!
//! Nothing here reads `std::env`; every machine path arrives in [`Environment`]. The prefix
//! launcher on Linux substitutes the Proton drive paths into the same value (launcher.md §12).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::error::LocateError;
use crate::layer::{FolderKind, FolderSpec, LayerProfile};

/// The machine-specific paths folder resolution needs, injected rather than read from `std::env`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Environment {
    /// `%LOCALAPPDATA%`; empty means the environment has no per-user application data folder.
    pub local_appdata: PathBuf,
    /// Candidate program-files roots (`<ProgramFiles>`, `<ProgramFiles(x86)>`).
    pub program_files: Vec<PathBuf>,
    /// Path separator to resolve profile suffixes with (`\` on Windows, `/` on Linux).
    pub sep: char,
    /// Extra variables by name (for example `USERPROFILE`, `HOME`).
    pub variables: BTreeMap<String, String>,
}

impl Environment {
    /// Build an environment with the given local app data path and separator.
    pub fn new(local_appdata: impl Into<PathBuf>, sep: char) -> Self {
        Self {
            local_appdata: local_appdata.into(),
            program_files: Vec::new(),
            sep,
            variables: BTreeMap::new(),
        }
    }
}

/// Resolved mods folders in loader order plus the per-user install folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModsFolders {
    /// Mods folders in loader order, first wins.
    pub folders: Vec<PathBuf>,
    /// The folder `sixm-client.dll` is installed into (the documented per-user `larp\mods`).
    pub install: PathBuf,
}

fn join_suffix(base: &Path, suffix: &str, sep: char) -> PathBuf {
    let separator = sep.to_string();
    let suffix = suffix
        .split('/')
        .filter(|component| !component.is_empty())
        .collect::<Vec<_>>()
        .join(&separator);
    if suffix.is_empty() {
        return base.to_path_buf();
    }
    let mut text = base.to_string_lossy().into_owned();
    if text.ends_with(['/', '\\']) {
        text.pop();
    }
    text.push(sep);
    text.push_str(&suffix);
    PathBuf::from(text)
}

fn parent_dir(path: &Path, sep: char) -> Option<PathBuf> {
    let text = path.to_string_lossy();
    let trimmed = text.trim_end_matches(sep);
    let (parent, _) = trimmed.rsplit_once(sep)?;
    if parent.is_empty() {
        return Some(PathBuf::from(sep.to_string()));
    }
    if parent.len() == 2 && parent.ends_with(':') {
        return Some(PathBuf::from(format!("{parent}{sep}")));
    }
    Some(PathBuf::from(parent))
}

fn root_separator(root: &Path) -> char {
    let text = root.to_string_lossy();
    if text.starts_with('/') {
        return '/';
    }
    if text.contains('\\') {
        return '\\';
    }
    if text.contains('/') {
        return '/';
    }
    std::path::MAIN_SEPARATOR
}

fn executable_dir(profile: &LayerProfile, root: &Path, sep: char) -> PathBuf {
    let first_dir = profile
        .executables
        .dirs
        .first()
        .map(String::as_str)
        .unwrap_or("");
    if first_dir.is_empty() {
        root.to_path_buf()
    } else {
        join_suffix(root, first_dir, sep)
    }
}

fn resolve_spec(
    profile: &LayerProfile,
    spec: &FolderSpec,
    root: &Path,
    env: &Environment,
) -> Result<PathBuf, LocateError> {
    let exe_dir = executable_dir(profile, root, env.sep);
    let base = match spec.kind {
        FolderKind::Root => root.to_path_buf(),
        FolderKind::ExeDir => exe_dir,
        FolderKind::ExeDirParent => parent_dir(&exe_dir, env.sep).ok_or_else(|| {
            LocateError::ProfileInvalid {
                profile: profile.id.to_string(),
                message: format!(
                    "cannot resolve exe_dir_parent for `{}` (the executable directory has no parent)",
                    root.display()
                ),
            }
        })?,
        FolderKind::LocalAppData => env.local_appdata.clone(),
    };
    Ok(join_suffix(&base, &spec.suffix, env.sep))
}

/// Resolve a profile's mods folders and install folder against `root` and the injected environment.
pub fn resolve_folders(
    profile: &LayerProfile,
    root: &Path,
    env: &Environment,
) -> Result<ModsFolders, LocateError> {
    let needs_local_appdata = profile
        .mods
        .folders
        .iter()
        .any(|folder| folder.kind == FolderKind::LocalAppData)
        || profile
            .mods
            .install_folder
            .as_ref()
            .is_some_and(|folder| folder.kind == FolderKind::LocalAppData);
    if needs_local_appdata && env.local_appdata.as_os_str().is_empty() {
        return Err(LocateError::MissingLocalAppData {
            profile: profile.id.as_str(),
        });
    }
    let mut folders = Vec::with_capacity(profile.mods.folders.len());
    for folder in &profile.mods.folders {
        folders.push(resolve_spec(profile, folder, root, env)?);
    }
    let install_spec =
        profile
            .mods
            .install_folder
            .as_ref()
            .ok_or(LocateError::MissingInstallFolder {
                profile: profile.id.as_str(),
            })?;
    let install = resolve_spec(profile, install_spec, root, env)?;
    Ok(ModsFolders { folders, install })
}

/// Every executable candidate for `profile` under `root`, in profile order.
pub fn exe_candidates(profile: &LayerProfile, root: &Path) -> Vec<PathBuf> {
    let sep = root_separator(root);
    let mut candidates = Vec::new();
    for dir in &profile.executables.dirs {
        let base = if dir.is_empty() {
            root.to_path_buf()
        } else {
            join_suffix(root, dir, sep)
        };
        for name in &profile.executables.names {
            let path = join_suffix(&base, name, sep);
            if !candidates.contains(&path) {
                candidates.push(path);
            }
        }
    }
    candidates
}

/// The first existing executable candidate for `profile` under `root`.
pub fn find_executable(profile: &LayerProfile, root: &Path) -> Option<PathBuf> {
    exe_candidates(profile, root)
        .into_iter()
        .find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {
    use super::{Environment, exe_candidates, find_executable, resolve_folders};
    use crate::layer::LayerId;
    use crate::profile::profile;
    use std::path::{Path, PathBuf};

    fn windows_env() -> Environment {
        Environment::new(r"C:\Users\ana\AppData\Local", '\\')
    }

    #[test]
    fn three_folder_order_per_profile() {
        let root = Path::new(r"C:\Games\larp");
        let env = windows_env();
        for id in [LayerId::Larp, LayerId::LarpAmd] {
            let resolved = resolve_folders(profile(id), root, &env).expect("resolve");
            assert_eq!(
                resolved.folders,
                vec![
                    PathBuf::from(r"C:\Games\larp\mods"),
                    PathBuf::from(r"C:\Games\larp\bin\mods"),
                    PathBuf::from(r"C:\Users\ana\AppData\Local\larp\mods"),
                ]
            );
            assert_eq!(resolved.install, resolved.folders[2]);
        }

        let revictory_root = Path::new(r"C:\Games\ReVictory");
        let resolved = resolve_folders(profile(LayerId::Revictory), revictory_root, &env)
            .expect("resolve revictory");
        assert_eq!(
            resolved.folders,
            vec![
                PathBuf::from(r"C:\Games\mods"),
                PathBuf::from(r"C:\Games\ReVictory\mods"),
                PathBuf::from(r"C:\Users\ana\AppData\Local\larp\mods"),
            ]
        );
        assert_eq!(resolved.install, resolved.folders[2]);
    }

    #[test]
    fn missing_local_appdata_is_an_error() {
        let env = Environment::new("", '\\');
        let error = resolve_folders(profile(LayerId::Larp), Path::new(r"C:\Games\larp"), &env)
            .expect_err("missing local_appdata must fail");
        assert!(error.to_string().contains("local_appdata"), "{error}");
    }

    #[test]
    fn windows_and_linux_separators() {
        let windows = Environment::new("C:\\Users\\ana\\AppData\\Local", '\\');
        let resolved = resolve_folders(
            profile(LayerId::Larp),
            Path::new("C:\\Games\\larp"),
            &windows,
        )
        .expect("windows resolve");
        assert_eq!(
            resolved.folders,
            vec![
                PathBuf::from(r"C:\Games\larp\mods"),
                PathBuf::from(r"C:\Games\larp\bin\mods"),
                PathBuf::from(r"C:\Users\ana\AppData\Local\larp\mods"),
            ]
        );
        assert_eq!(resolved.install, resolved.folders[2]);
        let resolved = resolve_folders(
            profile(LayerId::Revictory),
            Path::new(r"C:\Games\ReVictory"),
            &windows,
        )
        .expect("windows revictory resolve");
        assert_eq!(
            resolved.folders,
            vec![
                PathBuf::from(r"C:\Games\mods"),
                PathBuf::from(r"C:\Games\ReVictory\mods"),
                PathBuf::from(r"C:\Users\ana\AppData\Local\larp\mods"),
            ]
        );
        assert_eq!(resolved.install, resolved.folders[2]);

        let linux = Environment::new("/home/ana/.local/share", '/');
        let resolved = resolve_folders(profile(LayerId::Larp), Path::new("/home/ana/Larp"), &linux)
            .expect("linux resolve");
        assert_eq!(
            resolved.folders,
            vec![
                PathBuf::from("/home/ana/Larp/mods"),
                PathBuf::from("/home/ana/Larp/bin/mods"),
                PathBuf::from("/home/ana/.local/share/larp/mods"),
            ]
        );
        assert_eq!(resolved.install, resolved.folders[2]);
        let resolved = resolve_folders(
            profile(LayerId::Revictory),
            Path::new("/home/ana/ReVictory"),
            &linux,
        )
        .expect("linux revictory resolve");
        assert_eq!(
            resolved.folders,
            vec![
                PathBuf::from("/home/ana/mods"),
                PathBuf::from("/home/ana/ReVictory/mods"),
                PathBuf::from("/home/ana/.local/share/larp/mods"),
            ]
        );
        assert_eq!(resolved.install, resolved.folders[2]);
    }

    #[test]
    fn exe_candidates_follow_the_profile_layout() {
        let root = Path::new(r"C:\Games\larp");
        assert_eq!(
            exe_candidates(profile(LayerId::Larp), root),
            vec![PathBuf::from(r"C:\Games\larp\bin\larp.exe")]
        );
        assert_eq!(
            exe_candidates(profile(LayerId::LarpAmd), root),
            vec![PathBuf::from(r"C:\Games\larp\bin\larp.exe")]
        );
        assert_eq!(
            exe_candidates(
                profile(LayerId::Revictory),
                Path::new(r"C:\Games\ReVictory")
            ),
            vec![PathBuf::from(r"C:\Games\ReVictory\ReVictory-RDNA3.exe")]
        );
        assert_eq!(
            exe_candidates(profile(LayerId::Victory), Path::new(r"C:\Games\VIctory")),
            vec![PathBuf::from(r"C:\Games\VIctory\victory.exe")]
        );

        let linux_root = Path::new("/home/ana/Larp");
        assert_eq!(
            exe_candidates(profile(LayerId::Larp), linux_root),
            vec![PathBuf::from("/home/ana/Larp/bin/larp.exe")]
        );
        assert_eq!(
            exe_candidates(
                profile(LayerId::Revictory),
                Path::new("/home/ana/ReVictory")
            ),
            vec![PathBuf::from("/home/ana/ReVictory/ReVictory-RDNA3.exe")]
        );
        assert_eq!(
            exe_candidates(profile(LayerId::Victory), Path::new("/home/ana/VIctory")),
            vec![PathBuf::from("/home/ana/VIctory/victory.exe")]
        );
    }

    #[test]
    fn find_executable_accepts_bin_layout() {
        let root = std::env::temp_dir().join(format!(
            "sixm-layers-locate-{}-{}",
            std::process::id(),
            "bin"
        ));
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).expect("create fixture");
        std::fs::write(bin.join("larp.exe"), b"fixture").expect("write exe");
        let found: Option<PathBuf> = find_executable(profile(LayerId::Larp), &root);
        assert_eq!(found, Some(bin.join("larp.exe")));
        let _ = std::fs::remove_dir_all(&root);
    }
}
