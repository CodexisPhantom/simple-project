//! Host profiles: the per-layer loading contract on top of `data/layers/*.toml`.
//!
//! A host profile is one of the compile-time constants in [`ALL`]. Folder and executable
//! facts are typed views over [`sixm_layers`]'s parsed [`LayerProfile`]; only the loading contract
//! that cannot be data lives here: image module-name hints, the present target and the DLL name.
//! [`detect`] is a pure matcher over a loaded module list.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};

use sixm_layers::{
    Detection, Environment, Executables, FolderSpec, LayerCapabilities, LayerId, LayerProfile,
    ModsSpec, StartSpec, SupportSpec,
};

/// The fixed client DLL file name (Q15 in answers-A.md).
pub const DLL_NAME: &str = "sixm-client.dll";

/// The swap-chain target a profile's present hook uses (ADR-0019).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentTarget {
    /// Hook the innermost real `Present` (after frame generation).
    Innermost,
    /// Hook the innermost real `Present`, falling back to the outermost per backend.
    InnermostWithOutermostFallback,
}

/// One loaded module in the process, from `EnumProcessModules` or a test list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleInfo {
    /// Module base name or full path (for example `larp.exe` or `C:\...\larp.exe`).
    pub name: String,
}

impl ModuleInfo {
    /// Build a module entry from its name or full path.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

/// The loading contract of one layer, layered over its parsed layer profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostProfile {
    /// The layer this profile describes.
    pub id: LayerId,
    /// The profile name logged and written to the status file.
    pub name: &'static str,
    /// Module-name prefixes that can add a game-image candidate; hints only (ADR-0022).
    pub image_name_hints: &'static [&'static str],
    /// Which swap chain the present hook targets (ADR-0019).
    pub present: PresentTarget,
    /// File name of the client DLL installed into the layer's mods folder.
    pub dll_name: &'static str,
}

/// Every host profile. PengVIn has none: it is a Linux program and loads a client of its own, not this
/// DLL. The first is the one before detection, which is why `larp` stays there.
pub static ALL: [HostProfile; 8] = [
    HostProfile {
        id: LayerId::Larp,
        name: LayerId::Larp.as_str(),
        image_name_hints: &[],
        present: PresentTarget::Innermost,
        dll_name: DLL_NAME,
    },
    HostProfile {
        id: LayerId::LarpAmd,
        name: LayerId::LarpAmd.as_str(),
        image_name_hints: &[],
        present: PresentTarget::InnermostWithOutermostFallback,
        dll_name: DLL_NAME,
    },
    HostProfile {
        id: LayerId::Revictory,
        name: LayerId::Revictory.as_str(),
        image_name_hints: &[],
        present: PresentTarget::Innermost,
        dll_name: DLL_NAME,
    },
    HostProfile {
        id: LayerId::Victory,
        name: LayerId::Victory.as_str(),
        image_name_hints: &["victory-image-", "darner-image-"],
        present: PresentTarget::Innermost,
        dll_name: DLL_NAME,
    },
    HostProfile {
        id: LayerId::Clancy,
        name: LayerId::Clancy.as_str(),
        image_name_hints: &["clancy-image-"],
        present: PresentTarget::Innermost,
        dll_name: DLL_NAME,
    },
    HostProfile {
        id: LayerId::VictoryBogdy,
        name: LayerId::VictoryBogdy.as_str(),
        image_name_hints: &["bogdy-image-"],
        present: PresentTarget::Innermost,
        dll_name: DLL_NAME,
    },
    HostProfile {
        id: LayerId::Kelvaroq,
        name: LayerId::Kelvaroq.as_str(),
        image_name_hints: &["kelvaroq-image-"],
        present: PresentTarget::Innermost,
        dll_name: DLL_NAME,
    },
    HostProfile {
        id: LayerId::LarpMoreBetter,
        name: LayerId::LarpMoreBetter.as_str(),
        // The game is the program itself, and is known by what it says of its symbols.
        image_name_hints: &[],
        present: PresentTarget::InnermostWithOutermostFallback,
        dll_name: DLL_NAME,
    },
];

static ACTIVE: AtomicU8 = AtomicU8::new(0);

#[cfg(test)]
pub(crate) static PROFILE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl HostProfile {
    /// The parsed layer profile behind this host profile.
    pub fn layer(&self) -> &'static LayerProfile {
        sixm_layers::profile::profile(self.id)
    }

    /// Mods folders in loader order, first wins.
    pub fn mods_folders(&self) -> &'static [FolderSpec] {
        &self.layer().mods.folders
    }

    /// The mods and install declaration of this layer.
    pub fn mods(&self) -> &'static ModsSpec {
        &self.layer().mods
    }

    /// The per-user install folder, when the layer has one.
    pub fn install_folder(&self) -> Option<&'static FolderSpec> {
        self.layer().mods.install_folder.as_ref()
    }

    /// The executable names and directories of this layer.
    pub fn executables(&self) -> &'static Executables {
        &self.layer().executables
    }

    /// The argv and cwd that run the layer.
    pub fn start(&self) -> &'static StartSpec {
        &self.layer().start
    }

    /// The capability flags backed by the spike runs.
    pub fn capabilities(&self) -> &'static LayerCapabilities {
        &self.layer().capabilities
    }

    /// Whether the launcher may install into this layer.
    pub fn support(&self) -> &'static SupportSpec {
        &self.layer().support
    }
}

/// Every host profile, in launcher order.
pub fn all() -> &'static [HostProfile] {
    &ALL
}

/// The host profile for one layer id, or `None` for a layer that does not load this DLL.
pub fn by_id(id: LayerId) -> Option<&'static HostProfile> {
    ALL.iter().find(|profile| profile.id == id)
}

/// The host profile for a profile name, or `None` for an unknown layer.
pub fn profile(name: &str) -> Option<&'static HostProfile> {
    LayerId::parse(name).and_then(by_id)
}

/// The host profile for the `larp` layer.
pub fn larp() -> &'static HostProfile {
    by_id(LayerId::Larp).expect("it is in `ALL`")
}

/// The host profile for the `larp-amd` layer.
pub fn larp_amd() -> &'static HostProfile {
    by_id(LayerId::LarpAmd).expect("it is in `ALL`")
}

/// The host profile for the `revictory` layer.
pub fn revictory() -> &'static HostProfile {
    by_id(LayerId::Revictory).expect("it is in `ALL`")
}

/// The host profile for the `victory` layer.
pub fn victory() -> &'static HostProfile {
    by_id(LayerId::Victory).expect("it is in `ALL`")
}

/// The profile selected for the current process; starts as `larp` until detection runs.
pub fn active() -> &'static HostProfile {
    let index = usize::from(ACTIVE.load(Ordering::Acquire)).min(ALL.len() - 1);
    &ALL[index]
}

/// Set the profile selected for the current process.
pub fn set_active(profile: &HostProfile) {
    let index = ALL
        .iter()
        .position(|candidate| candidate.id == profile.id)
        .unwrap_or(0);
    let code = u8::try_from(index).unwrap_or(0);
    ACTIVE.store(code, Ordering::Release);
}

/// Pick the profile matching a loaded module list.
///
/// Profile-name matches (the stem or a directory component of an executable module equal to the
/// layer id or display name) outrank executable-name matches, and longer names win over shorter
/// prefixes (`larp-amd` over `larp`). Non-executable modules such as DLLs do not contribute
/// profile-name matches, so a shared mods path cannot skew detection. A tie returns `None`: the
/// layer is never guessed (D12).
pub fn detect(modules: &[ModuleInfo]) -> Option<&'static HostProfile> {
    let mut best_score = 0usize;
    let mut best: Option<&'static HostProfile> = None;
    let mut tied = false;
    for candidate in all() {
        let score = module_score(modules, candidate);
        if score == 0 {
            continue;
        }
        if score > best_score {
            best_score = score;
            best = Some(candidate);
            tied = false;
        } else if score == best_score {
            tied = true;
        }
    }
    if tied { None } else { best }
}

fn module_score(modules: &[ModuleInfo], candidate: &HostProfile) -> usize {
    let layer = candidate.layer();
    let mut identifiers = vec![candidate.id.as_str()];
    if !layer
        .display_name
        .eq_ignore_ascii_case(candidate.id.as_str())
    {
        identifiers.push(layer.display_name.as_str());
    }
    let mut score = 0usize;
    for module in modules {
        let normalized = module.name.replace('\\', "/");
        let trimmed = normalized.trim_end_matches('/');
        if trimmed.is_empty() {
            continue;
        }
        let (directories, base) = trimmed
            .rsplit_once('/')
            .map_or(("", trimmed), |(directories, base)| (directories, base));
        let (stem, extension) = base
            .rsplit_once('.')
            .map_or((base, None), |(stem, extension)| (stem, Some(extension)));
        let executable_module =
            extension.is_none_or(|extension| extension.eq_ignore_ascii_case("exe"));
        if executable_module {
            for identifier in &identifiers {
                if identifier.is_empty() {
                    continue;
                }
                if stem.eq_ignore_ascii_case(identifier) {
                    score += identifier.chars().count();
                }
                for segment in directories.split('/') {
                    if segment.eq_ignore_ascii_case(identifier) {
                        score += identifier.chars().count();
                    }
                }
            }
        }
        let executable_match = layer
            .executables
            .names
            .iter()
            .chain(&layer.executables.process_names)
            .any(|name| name.eq_ignore_ascii_case(base));
        if executable_match {
            score += 1;
        }
    }
    score
}

/// Detect the current process's host profile from its executable and layer fingerprint.
///
/// The layer fingerprint on the executable's ancestor folders distinguishes the two `larp.exe`
/// variants; the module-name matcher is the fallback.
pub fn detect_current_process() -> Option<&'static HostProfile> {
    let executable = std::env::current_exe().ok()?;
    detect_executable(&executable)
}

fn detect_executable(executable: &Path) -> Option<&'static HostProfile> {
    if let Some(profile) = detect_by_ancestors(executable) {
        return Some(profile);
    }
    detect(&[ModuleInfo::new(executable.to_string_lossy())])
}

fn detect_by_ancestors(executable: &Path) -> Option<&'static HostProfile> {
    let env = Environment::new(PathBuf::new(), std::path::MAIN_SEPARATOR);
    let mut root = executable.parent();
    for _ in 0..3 {
        let dir = root?;
        if let Detection::Identified { id, .. } = sixm_layers::detect::detect(dir, &env) {
            return by_id(id);
        }
        root = dir.parent();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{
        ModuleInfo, PresentTarget, active, by_id, detect, detect_by_ancestors, detect_executable,
        larp, larp_amd, profile, revictory, set_active, victory,
    };
    use sixm_layers::LayerId;
    use std::path::{Path, PathBuf};
    use std::sync::PoisonError;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "sixm-host-profile-{tag}-{}-{id}",
            std::process::id()
        ))
    }

    fn write_fixture(root: &Path, files: &[&str]) {
        for relative in files {
            let path = root.join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create fixture directory");
            }
            std::fs::write(&path, b"fixture").expect("write fixture file");
        }
    }

    #[test]
    fn detect_picks_the_profile_for_each_mvp_layer() {
        let cases = [
            (["ntdll.dll", "larp.exe"], "larp", PresentTarget::Innermost),
            (
                ["ntdll.dll", "larp-amd.exe"],
                "larp-amd",
                PresentTarget::InnermostWithOutermostFallback,
            ),
            (
                ["ntdll.dll", "ReVictory-RDNA3.exe"],
                "revictory",
                PresentTarget::Innermost,
            ),
        ];
        for (modules, expected, present) in cases {
            let list: Vec<ModuleInfo> = modules.into_iter().map(ModuleInfo::new).collect();
            let found = detect(&list).unwrap_or_else(|| panic!("no profile for {modules:?}"));
            assert_eq!(found.name, expected, "{modules:?}");
            assert_eq!(found.present, present, "{modules:?}");
        }
    }

    #[test]
    fn unknown_layer_yields_none() {
        let unknown = [
            ModuleInfo::new("ntdll.dll"),
            ModuleInfo::new("kernel32.dll"),
            ModuleInfo::new("unknown-layer.exe"),
        ];
        assert!(detect(&unknown).is_none());
        assert!(profile("unknown-layer").is_none());
    }

    #[test]
    fn detect_ignores_shared_install_folder_dll_paths() {
        let modules = [
            r"C:\Games\larp-amd\bin\larp.exe",
            r"C:\Users\ana\AppData\Local\larp\mods\sixm-client.dll",
        ];
        let list: Vec<ModuleInfo> = modules.into_iter().map(ModuleInfo::new).collect();
        let found = detect(&list).expect("larp-amd must win despite the shared larp mods path");
        assert_eq!(found.name, "larp-amd");
    }

    #[test]
    fn detect_ignores_multiple_dlls_in_the_shared_install_folder() {
        let modules = [
            r"C:\Games\larp-amd\bin\larp.exe",
            r"C:\Users\ana\AppData\Local\larp\mods\sixm-client.dll",
            r"C:\Users\ana\AppData\Local\larp\mods\larp.dll",
            r"C:\Users\ana\AppData\Local\larp\mods\mod-a.dll",
            r"C:\Users\ana\AppData\Local\larp\mods\mod-b.dll",
        ];
        let list: Vec<ModuleInfo> = modules.into_iter().map(ModuleInfo::new).collect();
        let found = detect(&list)
            .expect("extra DLLs in the shared install folder must not decide the layer");
        assert_eq!(found.name, "larp-amd");
    }

    #[test]
    fn detect_does_not_double_count_extensionless_module_names() {
        let modules = ["larp", "larp-amd.exe"];
        let list: Vec<ModuleInfo> = modules.into_iter().map(ModuleInfo::new).collect();
        let found = detect(&list).expect("larp-amd must outrank the shorter larp identifier");
        assert_eq!(found.name, "larp-amd");
    }

    #[test]
    fn detect_by_ancestors_finds_the_layer_from_fingerprint_markers() {
        let cases = [
            (
                "larp",
                &["bin/larp.exe", "controls.example.ini"][..],
                "larp",
            ),
            (
                "larp-amd",
                &["bin/larp.exe", "launcher.cmd"][..],
                "larp-amd",
            ),
            (
                "revictory",
                &["ReVictory-RDNA3.exe", ".revictory-bundle"][..],
                "revictory",
            ),
            ("victory", &["victory.exe"][..], "victory"),
            // The new layers, each by the program its game process runs.
            (
                "clancy",
                &["bin/clancy.exe", "Clancy Launcher.exe"][..],
                "clancy",
            ),
            // Under `CLANCY_HOST_NAME` the program goes by another name in the same folder.
            (
                "clancy-renamed",
                &["bin/host.exe", "bin/clancy.exe", "Clancy Launcher.exe"][..],
                "clancy",
            ),
            (
                "victory-bogdy",
                &["victory-amd.exe", "scripts/settings.schema.json"][..],
                "victory-bogdy",
            ),
            (
                "kelvaroq",
                &["native/kelvaroq-engine.exe", "kelvaroq-cli.exe"][..],
                "kelvaroq",
            ),
            (
                "larp-more-better",
                &["larp.exe", "larp-manifest.json"][..],
                "larp-more-better",
            ),
        ];
        for (tag, files, expected) in cases {
            let root = temp_dir(tag);
            write_fixture(&root, files);
            let executable = root.join(files[0]);
            let found = detect_by_ancestors(&executable)
                .unwrap_or_else(|| panic!("no profile for {tag} layout at {}", root.display()));
            assert_eq!(found.name, expected, "layout {tag}");
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn detect_executable_falls_back_to_the_module_name_without_fingerprints() {
        let root = temp_dir("fallback");
        std::fs::create_dir_all(&root).expect("create temp dir");
        let executable = root.join("larp-amd.exe");
        let found = detect_executable(&executable).expect("module-name fallback");
        assert_eq!(found.name, "larp-amd");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn active_follows_set_active_and_defaults_to_larp() {
        struct Restore;
        impl Drop for Restore {
            fn drop(&mut self) {
                set_active(larp());
            }
        }

        let _guard = super::PROFILE_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        assert_eq!(active().name, "larp");
        let restore = Restore;
        set_active(larp_amd());
        assert_eq!(active().name, "larp-amd");
        set_active(revictory());
        assert_eq!(active().name, "revictory");
        set_active(victory());
        assert_eq!(active().name, "victory");
        drop(restore);
        assert_eq!(active().name, "larp");
    }

    #[test]
    fn profiles_are_typed_views_over_the_layer_data() {
        for id in LayerId::ALL {
            let Some(host) = by_id(id) else {
                assert_eq!(id, LayerId::Pengvin, "every layer on Windows has one");
                continue;
            };
            let layer = sixm_layers::profile::profile(id);
            assert_eq!(host.layer(), layer);
            assert_eq!(host.mods_folders(), layer.mods.folders.as_slice());
            assert_eq!(host.install_folder(), layer.mods.install_folder.as_ref());
            assert_eq!(host.start(), &layer.start);
            assert_eq!(host.executables(), &layer.executables);
            assert_eq!(host.dll_name, "sixm-client.dll");
        }
        assert_eq!(larp(), profile("larp").expect("larp"));
        assert_eq!(larp_amd(), profile("larp-amd").expect("larp-amd"));
        assert_eq!(revictory(), profile("revictory").expect("revictory"));
        assert_eq!(victory(), profile("victory").expect("victory"));
        assert_eq!(
            larp_amd().present,
            PresentTarget::InnermostWithOutermostFallback
        );
        assert_eq!(larp().present, PresentTarget::Innermost);
    }
}
