//! Host profiles: the per-layer loading contract on top of `data/layers/*.toml`.
//!
//! A host profile is one of the four compile-time constants in [`ALL`]. Folder and executable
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

/// Every host profile, in launcher order.
pub static ALL: [HostProfile; 4] = [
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
];

static ACTIVE: AtomicU8 = AtomicU8::new(0);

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

/// The host profile for one layer id.
pub fn by_id(id: LayerId) -> &'static HostProfile {
    ALL.iter()
        .find(|profile| profile.id == id)
        .expect("every LayerId has a host profile")
}

/// The host profile for a profile name, or `None` for an unknown layer.
pub fn profile(name: &str) -> Option<&'static HostProfile> {
    LayerId::parse(name).map(by_id)
}

/// The host profile for the `larp` layer.
pub fn larp() -> &'static HostProfile {
    by_id(LayerId::Larp)
}

/// The host profile for the `larp-amd` layer.
pub fn larp_amd() -> &'static HostProfile {
    by_id(LayerId::LarpAmd)
}

/// The host profile for the `revictory` layer.
pub fn revictory() -> &'static HostProfile {
    by_id(LayerId::Revictory)
}

/// The host profile for the `victory` layer.
pub fn victory() -> &'static HostProfile {
    by_id(LayerId::Victory)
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
/// Profile-name matches (a module stem or path component equal to the layer id or display name)
/// outrank executable-name matches, and longer names win over shorter prefixes (`larp-amd` over
/// `larp`). A tie returns `None`: the layer is never guessed (D12).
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
        let base = trimmed.rsplit('/').next().unwrap_or(trimmed);
        let stem = base.rsplit_once('.').map_or(base, |(stem, _)| stem);
        for identifier in &identifiers {
            if identifier.is_empty() {
                continue;
            }
            if stem.eq_ignore_ascii_case(identifier) {
                score += identifier.chars().count();
            }
            for segment in trimmed.split('/') {
                if segment.eq_ignore_ascii_case(identifier) {
                    score += identifier.chars().count();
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
    if let Some(profile) = detect_by_ancestors(&executable) {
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
            return Some(by_id(id));
        }
        root = dir.parent();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{
        ModuleInfo, PresentTarget, by_id, detect, larp, larp_amd, profile, revictory, victory,
    };
    use sixm_layers::LayerId;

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
    fn profiles_are_typed_views_over_the_layer_data() {
        for id in LayerId::ALL {
            let host = by_id(id);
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
