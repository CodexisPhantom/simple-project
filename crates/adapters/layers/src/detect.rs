//! Fingerprint scoring and the one-unique-match rule (launcher.md §4, M1-011 spike 11).
//!
//! Detection reads only the filesystem: for each profile it checks that an executable candidate
//! exists and that every declared fingerprint marker agrees with the tree. Exactly one matching
//! profile yields [`Detection::Identified`]; several yield [`Detection::Ambiguous`] for the user to
//! choose; none yields [`Detection::Unknown`]. There is no registry lookup and no tie-breaking
//! heuristic.

use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::layer::{Evidence, LayerId, LayerProfile};
use crate::locate::{Environment, exe_candidates, find_executable};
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
            fingerprint: fingerprint_digest(root, only),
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

/// Candidate roots offered by a first-run scan, before the bounded directory walk.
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
        Evidence::Present => pe_has_version_resource(&executable).unwrap_or(false),
        Evidence::Absent => !pe_has_version_resource(&executable).unwrap_or(false),
        Evidence::ToMeasure => true,
    }
}

fn fingerprint_digest(root: &Path, profile: &LayerProfile) -> FingerprintDigest {
    let mut hasher = Sha256::new();
    hasher.update(b"sixm-layers fingerprint v1\0");
    hasher.update(profile.id.as_str().as_bytes());
    for candidate in exe_candidates(profile, root) {
        let relative = candidate
            .strip_prefix(root)
            .unwrap_or(&candidate)
            .to_string_lossy()
            .replace('\\', "/");
        hasher.update(b"\0exe:");
        hasher.update(relative.as_bytes());
        match std::fs::metadata(&candidate) {
            Ok(metadata) => {
                hasher.update(b":len=");
                hasher.update(metadata.len().to_le_bytes());
            }
            Err(_) => hasher.update(b":missing"),
        }
    }
    let mut marker_paths = Vec::new();
    for relative in profile
        .fingerprint
        .files_any
        .iter()
        .chain(&profile.fingerprint.files_none)
        .chain(&profile.fingerprint.dirs_any)
    {
        marker_paths.push(relative.clone());
    }
    marker_paths.sort();
    marker_paths.dedup();
    for relative in marker_paths {
        hasher.update(b"\0marker:");
        hasher.update(relative.as_bytes());
        let state: &[u8] = if root.join(&relative).exists() {
            b"=present"
        } else {
            b"=absent"
        };
        hasher.update(state);
    }
    let digest: [u8; 32] = hasher.finalize().into();
    FingerprintDigest(digest)
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn resource_directory_has_version(resource: &[u8]) -> bool {
    const RT_VERSION: u32 = 16;
    let named = read_u16(resource, 12);
    let ids = read_u16(resource, 14);
    let (Some(named), Some(ids)) = (named, ids) else {
        return false;
    };
    let total = u32::from(named) + u32::from(ids);
    for index in 0..total {
        let Some(entry) = 16usize.checked_add((index as usize).saturating_mul(8)) else {
            return false;
        };
        let Some(name_or_id) = read_u32(resource, entry) else {
            return false;
        };
        if name_or_id == RT_VERSION {
            return true;
        }
    }
    false
}

/// Whether the PE image at `path` has an `RT_VERSION` resource (a version resource).
fn pe_has_version_resource(path: &Path) -> std::io::Result<bool> {
    let mut file = File::open(path)?;
    let mut header = vec![0u8; 64 * 1024];
    let read = file.read(&mut header)?;
    header.truncate(read);
    let Some(e_lfanew) = read_u32(&header, 0x3c).map(|value| value as usize) else {
        return Ok(false);
    };
    if header.get(e_lfanew..e_lfanew.saturating_add(4)) != Some(b"PE\0\0") {
        return Ok(false);
    }
    let coff = e_lfanew + 4;
    let Some(sections) = read_u16(&header, coff + 2) else {
        return Ok(false);
    };
    let Some(optional_size) = read_u16(&header, coff + 16) else {
        return Ok(false);
    };
    let optional = coff + 20;
    let magic = read_u16(&header, optional).unwrap_or(0);
    let (number_of_rva_and_sizes_offset, data_directories_offset) = match magic {
        0x10b => (92usize, 96usize),
        0x20b => (108usize, 112usize),
        _ => return Ok(false),
    };
    if usize::from(optional_size) < data_directories_offset + 3 * 8 {
        return Ok(false);
    }
    let dirs = optional.saturating_add(data_directories_offset);
    let Some(number_of_rva_and_sizes) = read_u32(
        &header,
        optional.saturating_add(number_of_rva_and_sizes_offset),
    ) else {
        return Ok(false);
    };
    if number_of_rva_and_sizes < 3 {
        return Ok(false);
    }
    let Some(resource_rva) = read_u32(&header, dirs.saturating_add(2 * 8)) else {
        return Ok(false);
    };
    let Some(resource_size) = read_u32(&header, dirs.saturating_add(2 * 8 + 4)) else {
        return Ok(false);
    };
    if resource_rva == 0 || resource_size == 0 {
        return Ok(false);
    }
    let Some(section_table) = optional.checked_add(usize::from(optional_size)) else {
        return Ok(false);
    };
    for index in 0..usize::from(sections) {
        let Some(section) = section_table.checked_add(index.saturating_mul(40)) else {
            break;
        };
        let Some(virtual_size) = read_u32(&header, section + 8) else {
            break;
        };
        let Some(virtual_address) = read_u32(&header, section + 12) else {
            break;
        };
        let Some(raw_size) = read_u32(&header, section + 16) else {
            break;
        };
        let Some(raw_offset) = read_u32(&header, section + 20) else {
            break;
        };
        let span = virtual_size.max(raw_size);
        if resource_rva >= virtual_address && resource_rva < virtual_address.saturating_add(span) {
            let file_offset =
                u64::from(raw_offset).saturating_add(u64::from(resource_rva - virtual_address));
            if file.seek(SeekFrom::Start(file_offset)).is_err() {
                return Ok(false);
            }
            let size = usize::try_from(resource_size.min(16 * 1024 * 1024)).unwrap_or(0);
            let mut resource = vec![0u8; size];
            let read = file.read(&mut resource)?;
            resource.truncate(read);
            return Ok(resource_directory_has_version(&resource));
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::{
        Detection, UnknownReason, detect, pe_has_version_resource, resource_directory_has_version,
    };
    use crate::layer::LayerId;
    use crate::locate::Environment;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "sixm-layers-detect-{tag}-{}-{id}",
            std::process::id()
        ))
    }

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        std::fs::write(path, b"fixture").expect("write fixture file");
    }

    fn env_for(local_appdata: &str) -> Environment {
        Environment::new(local_appdata, std::path::MAIN_SEPARATOR)
    }

    fn larp_tree(root: &Path) {
        touch(&root.join("bin").join("larp.exe"));
        std::fs::create_dir_all(root.join("bin")).expect("create bin dir");
        touch(&root.join("controls.example.ini"));
        touch(&root.join("LICENSE.txt"));
    }

    fn larp_amd_tree(root: &Path) {
        touch(&root.join("bin").join("larp.exe"));
        std::fs::create_dir_all(root.join("bin")).expect("create bin dir");
        touch(&root.join("launcher.cmd"));
        touch(&root.join("bindings.ini"));
    }

    fn revictory_tree(root: &Path) {
        touch(&root.join("ReVictory-RDNA3.exe"));
        touch(&root.join(".revictory-bundle"));
    }

    fn victory_tree(root: &Path) {
        touch(&root.join("victory.exe"));
    }

    #[test]
    fn larp_and_larp_amd_are_told_apart_by_the_file_set() {
        let env = env_for(r"C:\Users\ana\AppData\Local");
        let larp_root = temp_dir("larp");
        larp_tree(&larp_root);
        match detect(&larp_root, &env) {
            Detection::Identified {
                id, fingerprint, ..
            } => {
                assert_eq!(id, LayerId::Larp);
                assert!(fingerprint.to_string().starts_with("sha256:"));
            }
            other => panic!("expected Larp, got {other:?}"),
        }

        let amd_root = temp_dir("larp-amd");
        larp_amd_tree(&amd_root);
        match detect(&amd_root, &env) {
            Detection::Identified { id, .. } => assert_eq!(id, LayerId::LarpAmd),
            other => panic!("expected LarpAmd, got {other:?}"),
        }

        let _ = std::fs::remove_dir_all(larp_root);
        let _ = std::fs::remove_dir_all(amd_root);
    }

    #[test]
    fn revictory_and_victory_detect_by_executable_and_marker() {
        let env = env_for(r"C:\Users\ana\AppData\Local");
        let revictory_root = temp_dir("revictory");
        revictory_tree(&revictory_root);
        match detect(&revictory_root, &env) {
            Detection::Identified { id, .. } => assert_eq!(id, LayerId::Revictory),
            other => panic!("expected Revictory, got {other:?}"),
        }

        let victory_root = temp_dir("victory");
        victory_tree(&victory_root);
        match detect(&victory_root, &env) {
            Detection::Identified { id, .. } => assert_eq!(id, LayerId::Victory),
            other => panic!("expected Victory, got {other:?}"),
        }
        assert!(
            !crate::profile::profile(LayerId::Victory)
                .capabilities
                .mods_loader
        );

        let _ = std::fs::remove_dir_all(revictory_root);
        let _ = std::fs::remove_dir_all(victory_root);
    }

    #[test]
    fn two_matching_profiles_return_ambiguous() {
        let env = env_for(r"C:\Users\ana\AppData\Local");
        let root = temp_dir("ambiguous");
        touch(&root.join("bin").join("larp.exe"));
        touch(&root.join("LICENSE.txt"));
        victory_tree(&root);
        match detect(&root, &env) {
            Detection::Ambiguous { candidates, .. } => {
                assert_eq!(candidates, vec![LayerId::Larp, LayerId::Victory]);
            }
            other => panic!("expected Ambiguous, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn empty_root_returns_unknown_no_executable() {
        let env = env_for(r"C:\Users\ana\AppData\Local");
        let root = temp_dir("empty");
        std::fs::create_dir_all(&root).expect("create root");
        match detect(&root, &env) {
            Detection::Unknown { reason, .. } => assert_eq!(reason, UnknownReason::NoExecutable),
            other => panic!("expected Unknown, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn executable_without_markers_returns_unknown_no_fingerprint_match() {
        let env = env_for(r"C:\Users\ana\AppData\Local");
        let root = temp_dir("no-markers");
        touch(&root.join("bin").join("larp.exe"));
        match detect(&root, &env) {
            Detection::Unknown { reason, .. } => {
                assert_eq!(reason, UnknownReason::NoFingerprintMatch)
            }
            other => panic!("expected Unknown, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn resource_directory_detects_version_type() {
        let mut resource = vec![0u8; 16 + 8];
        resource[14] = 1; // one id entry
        resource[16..20].copy_from_slice(&16u32.to_le_bytes());
        assert!(resource_directory_has_version(&resource));
        resource[16..20].copy_from_slice(&3u32.to_le_bytes());
        assert!(!resource_directory_has_version(&resource));
    }

    #[test]
    fn non_pe_file_has_no_version_resource() {
        let root = temp_dir("non-pe");
        touch(&root.join("fake.exe"));
        assert!(!pe_has_version_resource(&root.join("fake.exe")).expect("read fake"));
        let _ = std::fs::remove_dir_all(root);
    }

    fn synthetic_pe(resource_ids: &[u32], number_of_rva_and_sizes: u32) -> Vec<u8> {
        const E_LFANEW: usize = 0x40;
        const OPTIONAL_SIZE: u16 = 0xE0;
        const RAW_OFFSET: usize = 0x200;
        let coff = E_LFANEW + 4;
        let optional = coff + 20;
        let section_table = optional + usize::from(OPTIONAL_SIZE);
        let resource_directory = optional + 96 + 2 * 8;

        let mut resource = vec![0u8; 16 + 8 * resource_ids.len()];
        resource[12..14].copy_from_slice(&0u16.to_le_bytes());
        resource[14..16].copy_from_slice(&(resource_ids.len() as u16).to_le_bytes());
        for (index, id) in resource_ids.iter().enumerate() {
            let entry = 16 + index * 8;
            resource[entry..entry + 4].copy_from_slice(&id.to_le_bytes());
        }

        let mut image = vec![0u8; RAW_OFFSET + resource.len()];
        image[0x3c..0x40].copy_from_slice(&(E_LFANEW as u32).to_le_bytes());
        image[E_LFANEW..E_LFANEW + 4].copy_from_slice(b"PE\0\0");
        image[coff + 2..coff + 4].copy_from_slice(&1u16.to_le_bytes());
        image[coff + 16..coff + 18].copy_from_slice(&OPTIONAL_SIZE.to_le_bytes());
        image[optional..optional + 2].copy_from_slice(&0x10bu16.to_le_bytes());
        image[optional + 92..optional + 96].copy_from_slice(&number_of_rva_and_sizes.to_le_bytes());
        image[resource_directory..resource_directory + 4].copy_from_slice(&0x1000u32.to_le_bytes());
        image[resource_directory + 4..resource_directory + 8]
            .copy_from_slice(&(resource.len() as u32).to_le_bytes());
        image[section_table..section_table + 8].copy_from_slice(b".rsrc\0\0\0");
        image[section_table + 8..section_table + 12]
            .copy_from_slice(&(resource.len() as u32).to_le_bytes());
        image[section_table + 12..section_table + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        image[section_table + 16..section_table + 20]
            .copy_from_slice(&(resource.len() as u32).to_le_bytes());
        image[section_table + 20..section_table + 24]
            .copy_from_slice(&(RAW_OFFSET as u32).to_le_bytes());
        image[RAW_OFFSET..RAW_OFFSET + resource.len()].copy_from_slice(&resource);
        image
    }

    #[test]
    fn pe_version_resource_requires_rt_version() {
        let root = temp_dir("pe-version");
        std::fs::create_dir_all(&root).expect("create root");
        let version_path = root.join("version.exe");
        std::fs::write(&version_path, synthetic_pe(&[16], 16)).expect("write version pe");
        assert!(pe_has_version_resource(&version_path).expect("read version pe"));
        let icon_path = root.join("icon.exe");
        std::fs::write(&icon_path, synthetic_pe(&[3], 16)).expect("write icon pe");
        assert!(!pe_has_version_resource(&icon_path).expect("read icon pe"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn pe_without_three_data_directories_has_no_version_resource() {
        let root = temp_dir("pe-few-dirs");
        std::fs::create_dir_all(&root).expect("create root");
        let few_path = root.join("few-dirs.exe");
        std::fs::write(&few_path, synthetic_pe(&[16], 2)).expect("write few-dirs pe");
        assert!(!pe_has_version_resource(&few_path).expect("read few-dirs pe"));

        let mut short_header = synthetic_pe(&[16], 16);
        let coff = 0x40 + 4;
        short_header[coff + 16..coff + 18].copy_from_slice(&(96u16 + 8).to_le_bytes());
        let short_path = root.join("short-optional.exe");
        std::fs::write(&short_path, short_header).expect("write short-optional pe");
        assert!(!pe_has_version_resource(&short_path).expect("read short-optional pe"));
        let _ = std::fs::remove_dir_all(root);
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
