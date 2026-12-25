//! Fingerprint scoring and the one-unique-match rule (launcher.md §4, M1-011 spike 11).
//!
//! Detection reads only the filesystem: for each profile it checks that an executable candidate
//! exists and that every declared fingerprint marker agrees with the tree. Exactly one matching
//! profile yields [`Detection::Identified`]; several yield [`Detection::Ambiguous`] for the user to
//! choose; none yields [`Detection::Unknown`]. There is no registry lookup and no tie-breaking
//! heuristic.

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::layer::{Evidence, LayerId, LayerProfile};
use crate::locate::{Environment, exe_candidates, find_executable};
use crate::pe::has_version_resource;
use crate::profile::all_profiles;

/// Result of fingerprinting one candidate layer root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Detection {
    /// Exactly one profile matched.
    Identified {
        /// The matching profile.
        id: LayerId,
        /// The root that was fingerprinted.
        root: PathBuf,
        /// Digest of the matched evidence, stored by the launcher to notice later changes.
        fingerprint: FingerprintDigest,
    },
    /// More than one profile matched; the launcher asks the user and never guesses.
    Ambiguous {
        /// Every matching profile, in launcher order.
        candidates: Vec<LayerId>,
        /// The root that was fingerprinted.
        root: PathBuf,
    },
    /// No profile matched.
    Unknown {
        /// The root that was fingerprinted.
        root: PathBuf,
        /// Why no profile matched.
        reason: UnknownReason,
    },
}

/// Why [`detect`] returned [`Detection::Unknown`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnknownReason {
    /// No profile's executable exists under the root.
    NoExecutable,
    /// An executable exists, but no profile's fingerprint markers matched.
    NoFingerprintMatch,
}

/// SHA-256 digest of the evidence that identified a layer root.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FingerprintDigest(pub [u8; 32]);

impl FingerprintDigest {
    /// Raw digest bytes.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Lowercase hexadecimal digest without a prefix.
    pub fn to_hex(&self) -> String {
        let mut text = String::with_capacity(64);
        for byte in self.0 {
            use std::fmt::Write;
            let _ = write!(&mut text, "{byte:02x}");
        }
        text
    }
}

impl fmt::Display for FingerprintDigest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "sha256:{}", self.to_hex())
    }
}

/// Whether `root` is the release of a layer for Linux, which runs it with Proton: it has its
/// scripts in `linux/`, beside them a `README-LINUX` of larp or Clancy, or the start script of
/// VIctory Bogdy (launcher.md §12).
pub fn is_linux_release(root: &Path) -> bool {
    root.join("linux").is_dir()
        && ["README-LINUX.txt", "README-LINUX.md", "linux/play.sh"]
            .iter()
            .any(|file| root.join(file).is_file())
}

/// Fingerprint `root` and apply the one-unique-match rule.
pub fn detect(root: &Path, _env: &Environment) -> Detection {
    let candidates: Vec<&LayerProfile> = all_profiles()
        .iter()
        .filter(|profile| matches_profile(root, profile))
        .collect();

    match candidates.as_slice() {
        [only] => Detection::Identified {
            id: only.id,
            root: root.to_path_buf(),
            fingerprint: digest(root),
        },
        many if many.len() > 1 => Detection::Ambiguous {
            candidates: many.iter().map(|profile| profile.id).collect(),
            root: root.to_path_buf(),
        },
        _ => {
            let any_executable = all_profiles()
                .iter()
                .any(|profile| find_executable(profile, root).is_some());
            Detection::Unknown {
                root: root.to_path_buf(),
                reason: if any_executable {
                    UnknownReason::NoFingerprintMatch
                } else {
                    UnknownReason::NoExecutable
                },
            }
        }
    }
}

/// The layer the launcher works with, as its settings have it (launcher.md §4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerRecord {
    /// Which one it is.
    pub id: LayerId,
    /// Whether the user said so, because more than one profile matched.
    pub chosen: bool,
    /// Where it is.
    pub root: PathBuf,
    /// Its executable.
    pub exe: PathBuf,
    /// The [`digest`] of the root when the layer was picked, as text. It is only ever compared, so
    /// one that somebody broke with an editor is one that does not match.
    pub fingerprint: String,
    /// Where the client was installed for it.
    pub mods_folder: Option<PathBuf>,
}

/// What became of a layer since it was picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Revalidation {
    /// Nothing. The record holds, and with it the choice of the user.
    Unchanged,
    /// It was updated, switched or removed. The old record is still what is installed, until the
    /// user confirms the new one.
    Changed {
        /// What the settings say.
        before: LayerRecord,
        /// What is there now.
        now: Detection,
    },
}

/// Looks whether the layer of `record` is still the one that was picked. To be called on every
/// start.
pub fn revalidate(record: &LayerRecord, env: &Environment) -> Revalidation {
    if digest(&record.root).to_string() == record.fingerprint {
        return Revalidation::Unchanged;
    }
    Revalidation::Changed {
        before: record.clone(),
        now: detect(&record.root, env),
    }
}

/// Where a first-run scan starts: the usual install folders, then the roots of earlier runs.
/// Folders that do not exist are included; [`crate::scan::scan`] drops them.
pub fn candidate_roots(env: &Environment, remembered: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut push = |path: PathBuf| {
        if !path.as_os_str().is_empty() && !roots.contains(&path) {
            roots.push(path);
        }
    };
    for program_files in &env.program_files {
        push(program_files.clone());
    }
    if !env.local_appdata.as_os_str().is_empty() {
        push(env.local_appdata.join("Programs"));
    }
    if let Some(home) = env
        .variables
        .get("USERPROFILE")
        .or(env.variables.get("HOME"))
    {
        let home = PathBuf::from(home);
        push(home.join("Desktop"));
        push(home.join("Downloads"));
        // PengVIn installs itself with the data of the user; only Linux has no folder for programs.
        if env.local_appdata.as_os_str().is_empty() {
            let data = env.variables.get("XDG_DATA_HOME").map(PathBuf::from);
            let data = data.filter(|it| it.is_absolute());
            let data = data.unwrap_or_else(|| home.join(".local/share"));
            push(data.join("PengVIn"));
        }
    }
    for root in remembered {
        push(root.clone());
    }
    roots
}

fn matches_profile(root: &Path, profile: &LayerProfile) -> bool {
    let Some(executable) = find_executable(profile, root) else {
        return false;
    };
    let fingerprint = &profile.fingerprint;

    if fingerprint
        .files_none
        .iter()
        .any(|relative| root.join(relative).exists())
    {
        return false;
    }
    if !fingerprint.files_any.is_empty()
        && !fingerprint
            .files_any
            .iter()
            .any(|relative| root.join(relative).exists())
    {
        return false;
    }
    if !fingerprint.dirs_any.is_empty()
        && !fingerprint
            .dirs_any
            .iter()
            .any(|relative| root.join(relative).is_dir())
    {
        return false;
    }
    match fingerprint.version_resource {
        Evidence::Present => has_version_resource(&executable).unwrap_or(false),
        Evidence::Absent => !has_version_resource(&executable).unwrap_or(false),
        Evidence::ToMeasure => true,
    }
}

/// Digest of everything detection looks at under `root`. The launcher stores it with the chosen
/// layer; when it changes, the layer was updated or replaced and detection runs again.
///
/// It covers the evidence of every profile, not only of the one that matched, so a marker of
/// another layer that appears later changes it too. Evidence that cannot be read counts as absent,
/// as it does for [`detect`].
pub fn digest(root: &Path) -> FingerprintDigest {
    let mut executables = BTreeSet::new();
    let mut markers = BTreeSet::new();
    for profile in all_profiles() {
        executables.extend(exe_candidates(profile, root));
        let fingerprint = &profile.fingerprint;
        markers.extend(
            fingerprint
                .files_any
                .iter()
                .chain(&fingerprint.files_none)
                .chain(&fingerprint.dirs_any),
        );
    }

    let mut hasher = Sha256::new();
    hasher.update(b"sixm-layers fingerprint v2\0");
    for executable in executables {
        let relative = executable
            .strip_prefix(root)
            .unwrap_or(&executable)
            .to_string_lossy()
            .replace('\\', "/");
        hasher.update(b"\0exe:");
        hasher.update(relative.as_bytes());
        match std::fs::metadata(&executable) {
            Ok(metadata) => {
                hasher.update(b":len=");
                hasher.update(metadata.len().to_le_bytes());
            }
            Err(_) => hasher.update(b":missing"),
        }
    }
    for marker in markers {
        hasher.update(b"\0marker:");
        hasher.update(marker.as_bytes());
        let state: &[u8] = if root.join(marker).exists() {
            b"=present"
        } else {
            b"=absent"
        };
        hasher.update(state);
    }
    FingerprintDigest(hasher.finalize().into())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{MAIN_SEPARATOR, Path, PathBuf};

    use super::{Detection, LayerRecord, Revalidation, UnknownReason, detect, digest, revalidate};
    use crate::layer::LayerId;
    use crate::locate::Environment;

    /// Makes an install folder of larp, and gives the record of it.
    fn picked(test: &str, others: &[&str]) -> LayerRecord {
        let name = format!("sixm-layers-{test}-{}", std::process::id());
        let root = std::env::temp_dir().join(name);
        fs::create_dir_all(root.join("bin")).expect("folder");
        for file in ["bin/larp.exe", "controls.example.ini"]
            .iter()
            .chain(others)
        {
            fs::write(root.join(file), "fixture").expect("file");
        }
        LayerRecord {
            id: LayerId::Larp,
            chosen: !others.is_empty(),
            exe: PathBuf::from("bin/larp.exe"),
            fingerprint: digest(&root).to_string(),
            mods_folder: Some(root.join("mods")),
            root,
        }
    }

    #[test]
    fn changed_fingerprint_triggers_redetect() {
        let env = Environment::new("", MAIN_SEPARATOR);
        let record = picked("changed", &[]);
        assert_eq!(revalidate(&record, &env), Revalidation::Unchanged);

        // An update of the same layer.
        fs::write(record.root.join("bin/larp.exe"), "a longer fixture").expect("file");
        let Revalidation::Changed { before, now } = revalidate(&record, &env) else {
            panic!("it changed");
        };
        assert_eq!(before, record);
        let fingerprint = digest(&record.root);
        let (id, root) = (LayerId::Larp, record.root.clone());
        let updated = Detection::Identified {
            id,
            root: root.clone(),
            fingerprint,
        };
        assert_eq!(now, updated);

        fs::remove_dir_all(&root).expect("removed");
        let gone = Detection::Unknown {
            root,
            reason: UnknownReason::NoExecutable,
        };
        let (before, now) = (record.clone(), gone);
        let expected = Revalidation::Changed { before, now };
        assert_eq!(revalidate(&record, &env), expected);
    }

    #[test]
    fn chosen_layer_is_reused_while_the_fingerprint_matches() {
        let env = Environment::new("", MAIN_SEPARATOR);
        let mut record = picked("chosen", &["victory.exe"]);
        let ambiguous = detect(&record.root, &env);
        assert!(
            matches!(ambiguous, Detection::Ambiguous { .. }),
            "{ambiguous:?}"
        );
        assert_eq!(revalidate(&record, &env), Revalidation::Unchanged);

        // Now nobody knows what the user chose from.
        record.fingerprint = "sha256:".to_owned();
        let Revalidation::Changed { now, .. } = revalidate(&record, &env) else {
            panic!("the fingerprint does not match");
        };
        assert_eq!(now, ambiguous);
        fs::remove_dir_all(&record.root).expect("removed");
    }

    #[test]
    #[ignore = "spike 11 evidence: reads real release folders named by SIXM_SPIKE11_*_ROOT"]
    fn real_install_folders_detect_uniquely() {
        let local_appdata = std::env::var("LOCALAPPDATA").unwrap_or_default();
        let env = Environment::new(&local_appdata, std::path::MAIN_SEPARATOR);
        let checks = [
            ("SIXM_SPIKE11_LARP_ROOT", LayerId::Larp),
            ("SIXM_SPIKE11_LARP_AMD_ROOT", LayerId::LarpAmd),
            ("SIXM_SPIKE11_LARP_AMD_OLD_ROOT", LayerId::LarpAmd),
            ("SIXM_SPIKE11_REVICTORY_ROOT", LayerId::Revictory),
            ("SIXM_SPIKE11_VICTORY_ROOT", LayerId::Victory),
        ];
        let mut checked = 0;
        for (variable, expected) in checks {
            let Ok(root) = std::env::var(variable) else {
                continue;
            };
            if root.is_empty() {
                continue;
            }
            let detection = detect(Path::new(&root), &env);
            match detection {
                Detection::Identified { id, .. } => {
                    assert_eq!(id, expected, "{variable}={root}");
                    checked += 1;
                }
                other => panic!("{variable}={root}: expected {expected:?}, got {other:?}"),
            }
        }
        assert!(checked > 0, "set at least one SIXM_SPIKE11_*_ROOT variable");
    }
}
