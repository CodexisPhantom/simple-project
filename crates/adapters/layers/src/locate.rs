//! Folder resolution: injected [`Environment`] + layer root -> [`ModsFolders`] and executable
//! candidates.
//!
//! Nothing here reads `std::env`; every machine path arrives in [`Environment`]. The launcher on
//! Linux substitutes the paths of a Proton prefix into the same value ([`Environment::in_prefix`],
//! launcher.md §12).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::error::LocateError;
use crate::layer::{ClientFiles, FolderKind, FolderSpec, LayerProfile};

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

    /// This environment as a program in the Wine prefix at `prefix` sees it, with its folders as
    /// paths of this computer. `user` is the Windows user there, which depends on who made the prefix.
    pub fn in_prefix(&self, prefix: &Path, user: &str) -> Option<Self> {
        // An empty name would drop out of the path, and leave the folder of all users.
        if user.is_empty() {
            return None;
        }
        let local_appdata = format!(r"C:\users\{user}\AppData\Local");
        Some(Self {
            local_appdata: prefix_path(prefix, &local_appdata)?,
            sep: '/',
            ..self.clone()
        })
    }
}

/// Where the Wine prefix at `prefix` has what a Windows program calls `path`: `C:\…` is below
/// `drive_c`. None for another drive, which leads wherever the prefix says, and for a path that
/// climbs.
pub fn prefix_path(prefix: &Path, path: &str) -> Option<PathBuf> {
    let rest = path
        .strip_prefix("C:")
        .or_else(|| path.strip_prefix("c:"))?;
    let rest = rest.strip_prefix(['\\', '/'])?;
    let mut found = prefix.join("drive_c");
    for part in rest.split(['\\', '/']).filter(|it| !it.is_empty()) {
        if part == ".." || part == "." {
            return None;
        }
        found.push(part);
    }
    Some(found)
}

/// Resolved mods folders in loader order plus the per-user install folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModsFolders {
    /// Mods folders in loader order, first wins.
    pub folders: Vec<PathBuf>,
    /// The folder the client is installed into (for larp the documented per-user `larp\mods`).
    pub install: PathBuf,
    /// Which client files go there.
    pub client: ClientFiles,
}

impl ModsFolders {
    /// The library of the client where it is installed.
    pub fn library(&self) -> PathBuf {
        self.install.join(self.client.library())
    }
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

pub(crate) fn resolve_spec(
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
    // What the player has named in `folder_env` is read first. It takes the place of the folder of
    // SixM, and stands before a folder that the layer reads anyway.
    let named = profile
        .mods
        .folder_env
        .as_ref()
        .and_then(|name| env.variables.get(name))
        .filter(|value| !value.is_empty())
        .and_then(|value| named_folder(value, env.sep))
        // A relative one counts from where the layer runs, which is its root.
        .map(|value| root.join(value));
    // PengVIn has its mods folder in a file of the player, not in a variable.
    let named = match profile.client {
        ClientFiles::Pengvin => pengvin_mods(env).map(|value| root.join(value)),
        ClientFiles::Dll => named,
    };
    let mut folders = Vec::with_capacity(profile.mods.folders.len());
    for (index, folder) in profile.mods.folders.iter().enumerate() {
        match (&named, index) {
            (Some(named), 0) if folder.kind == FolderKind::LocalAppData => {
                folders.push(named.clone());
                continue;
            }
            (Some(named), 0) => folders.push(named.clone()),
            _ => {}
        }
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
    let install = match named {
        // The package is a folder in the mods folder.
        Some(named) if profile.client == ClientFiles::Pengvin => named.join("sixm"),
        Some(named) => named,
        None => resolve_spec(profile, install_spec, root, env)?,
    };
    Ok(ModsFolders {
        folders,
        install,
        client: profile.client,
    })
}

/// Where the player's PengVIn config is.
pub(crate) fn pengvin_config(env: &Environment) -> Option<PathBuf> {
    let home = env.variables.get("HOME").filter(|it| !it.is_empty());
    let named = env.variables.get("XDG_CONFIG_HOME").map(PathBuf::from);
    let folder = named.filter(|it| it.is_absolute());
    let folder = folder.or_else(|| Some(Path::new(home?).join(".config")))?;
    Some(folder.join("PengVIn/config.toml"))
}

/// `title.mods` of the player's PengVIn config, with `~` for their home. None without one, and also
/// for a file that PengVIn itself cannot read.
fn pengvin_mods(env: &Environment) -> Option<PathBuf> {
    let home = env.variables.get("HOME").map(PathBuf::from);
    let text = std::fs::read_to_string(pengvin_config(env)?).ok()?;
    let table: toml::Table = text.parse().ok()?;
    let mods = table.get("title")?.get("mods")?.as_str()?;
    match Path::new(mods).strip_prefix("~") {
        Ok(rest) => Some(home?.join(rest)),
        Err(_) => (!mods.is_empty()).then(|| PathBuf::from(mods)),
    }
}

/// The folder a variable names, as a path of this computer. On Linux the value is read by a
/// program under Proton, where `Z:` is the whole disk. Another drive leads wherever the prefix
/// says: None, and the folders of the layer count alone.
fn named_folder(value: &str, sep: char) -> Option<String> {
    let mut chars = value.chars();
    match (chars.next(), chars.next()) {
        (Some(drive), Some(':')) if sep == '/' => drive
            .eq_ignore_ascii_case(&'z')
            .then(|| value[2..].replace('\\', "/")),
        _ => Some(value.to_owned()),
    }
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
    use super::{Environment, exe_candidates, find_executable, prefix_path, resolve_folders};
    use crate::layer::LayerId;
    use crate::profile::{linux_profile, profile};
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
    fn prefix_path_mapping() {
        let map = |path| prefix_path(Path::new("/home/ana/pfx"), path);
        let mods = PathBuf::from("/home/ana/pfx/drive_c/users/u/AppData/Local/larp/mods");
        assert_eq!(
            map(r"C:\users\u\AppData\Local\larp\mods"),
            Some(mods.clone())
        );
        assert_eq!(map("c:/users/u/AppData/Local/larp/mods/"), Some(mods));
        for outside in [
            r"Z:\home\ana",
            r"C:mods",
            r"C:\..\..\etc",
            r"\\host\share",
            "",
        ] {
            assert_eq!(map(outside), None, "{outside}");
        }
    }

    #[test]
    fn a_prefix_takes_the_place_of_local_appdata() {
        let linux = Environment::new("", '/');
        let inside = linux
            .in_prefix(Path::new("/home/ana/pfx"), "someone")
            .expect("a user");
        let resolved =
            resolve_folders(profile(LayerId::Larp), Path::new("/home/ana/Larp"), &inside)
                .expect("resolve");
        let local = "/home/ana/pfx/drive_c/users/someone/AppData/Local/larp/mods";
        assert_eq!(resolved.install, PathBuf::from(local));
        assert_eq!(resolved.folders[0], PathBuf::from("/home/ana/Larp/mods"));
        assert_eq!(linux.in_prefix(Path::new("/home/ana/pfx"), ".."), None);
        assert_eq!(linux.in_prefix(Path::new("/home/ana/pfx"), ""), None);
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

    #[test]
    fn on_linux_a_named_folder_stands_before_that_of_the_layer() {
        let bogdy = linux_profile(LayerId::VictoryBogdy);
        let root = Path::new("/games/bogdy");
        let of = |value: Option<&str>| {
            let mut env = Environment::new("", '/');
            if let Some(value) = value {
                env.variables
                    .insert("BOGDY_MODS_DIR".to_owned(), value.to_owned());
            }
            let found = resolve_folders(bogdy, root, &env).expect("no prefix is needed");
            (found.install, found.folders)
        };
        let beside = PathBuf::from("/games/bogdy/mods");
        assert_eq!(of(None), (beside.clone(), vec![beside.clone()]));
        // `Z:` is the whole disk to a program under Proton.
        for value in ["/home/ana/mods", r"Z:\home\ana\mods"] {
            let named = PathBuf::from("/home/ana/mods");
            assert_eq!(
                of(Some(value)),
                (named.clone(), vec![named, beside.clone()])
            );
        }
        // Another drive is wherever the prefix says, so the folder of the layer counts alone.
        assert_eq!(of(Some(r"C:\mods")), (beside.clone(), vec![beside.clone()]));
    }
}
