//! Game image discovery by content (ADR-0022, game-adapter.md §5).
//!
//! The worker polls `EnumProcessModules` every 100 ms for up to 6000 attempts. A module is a
//! candidate when its CodeView `RSDS` PDB path ends in `game_scarlett_master.pdb`
//! (ASCII-case-insensitive) or its base name starts with a profile hint. Hints only add
//! candidates: the largest valid candidate must still be at least 64 MiB.

use std::time::Duration;

use sixm_gta6::image::Image;

use crate::error::{Error, Result};

/// Time between discovery attempts (game-adapter.md §5).
pub const POLL_INTERVAL: Duration = Duration::from_millis(100);
/// Retry budget: 6000 × 100 ms = 600 s (game-adapter.md §5).
pub const MAX_ATTEMPTS: u32 = 6000;
/// Initial size sanity floor (game-adapter.md §5).
pub const MIN_IMAGE_SIZE: usize = 64 * 1024 * 1024;
/// Shared library name suffix that identifies the game CodeView record.
pub const PDB_SUFFIX: &str = "game_scarlett_master.pdb";
/// Profile module-name hints; hints only add candidates.
///
/// `victory-image-` and `darner-image-` are the initial ViceHook prefixes; `larp-image-` is
/// the prefix the larp prepare code gives the patched image copy
/// (`third_party/vodka/crates/larp-loader/src/prepare.rs:28-31`). Whether every layer maps the
/// image under that name is pending in-game verification.
pub const IMAGE_NAME_HINTS: &[&str] = &["larp-image-", "victory-image-", "darner-image-"];

/// One loaded module as reported by the Windows loader.
#[derive(Clone, Debug)]
pub struct ModuleInfo {
    /// Module base address.
    pub base: *const u8,
    /// Mapped module size.
    pub size: usize,
    /// Base module name (`Game.exe`, `foo.dll`).
    pub name: String,
}

/// The selected game image.
#[derive(Clone, Debug)]
pub struct GameImage {
    /// Image base address.
    pub base: *mut u8,
    /// `OptionalHeader.SizeOfImage`.
    pub size: usize,
    /// Base name of the module the image was found as.
    pub module_name: String,
}

fn ascii_starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    let text = text.as_bytes();
    let prefix = prefix.as_bytes();
    text.len() >= prefix.len() && text[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn pdb_suffix_matches(pdb_name: &str) -> bool {
    let bytes = pdb_name.as_bytes();
    let suffix = PDB_SUFFIX.as_bytes();
    bytes.len() >= suffix.len() && bytes[bytes.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// Select the largest eligible candidate from `modules`, rejecting anything below `min_size`.
///
/// The function is pure over `modules` so the rule can be tested against synthetic PE images.
///
/// # Safety
/// For every module in `modules`, `base` must point to a readable mapping of at least `size`
/// bytes that stays valid for the duration of this call.
pub unsafe fn select_candidate(
    modules: &[ModuleInfo],
    hints: &[&str],
    min_size: usize,
) -> Option<GameImage> {
    let mut best: Option<GameImage> = None;
    for module in modules {
        // SAFETY: the caller guarantees `module.base` covers `module.size` readable bytes for
        // this call; `Image::from_mapped` bounds-checks every offset against `module.size`.
        let Ok(image) = (unsafe { Image::from_mapped(module.base, module.size) }) else {
            continue;
        };
        let pdb_match = image
            .code_view()
            .is_some_and(|code_view| pdb_suffix_matches(&code_view.pdb_name));
        let hint_match = hints
            .iter()
            .any(|hint| ascii_starts_with_ignore_case(&module.name, hint));
        if !pdb_match && !hint_match {
            continue;
        }
        let size = image.size_of_image();
        if best.as_ref().is_none_or(|current| size > current.size) {
            best = Some(GameImage {
                base: module.base as *mut u8,
                size,
                module_name: module.name.clone(),
            });
        }
    }
    best.filter(|candidate| candidate.size >= min_size)
}

/// Asks `modules` for the loaded modules, every `poll` and up to `attempts` times, until the game
/// image is one of them.
///
/// # Safety
/// What `modules` returns must meet the contract of [`select_candidate`].
pub unsafe fn discover(
    poll: Duration,
    attempts: u32,
    mut modules: impl FnMut() -> Result<Vec<ModuleInfo>>,
) -> Result<GameImage> {
    let attempts = attempts.max(1);
    for attempt in 0..attempts {
        if attempt > 0 {
            std::thread::sleep(poll);
        }
        // SAFETY: the caller vouches for the modules.
        let candidate = unsafe { select_candidate(&modules()?, IMAGE_NAME_HINTS, MIN_IMAGE_SIZE) };
        if let Some(candidate) = candidate {
            return Ok(candidate);
        }
    }
    Err(Error::ImageNotFound { attempts })
}

#[cfg(test)]
mod tests {
    use super::{GameImage, MIN_IMAGE_SIZE, ModuleInfo, PDB_SUFFIX, discover, select_candidate};
    use std::time::Duration;

    fn select(modules: &[ModuleInfo], hints: &[&str], min_size: usize) -> Option<GameImage> {
        // SAFETY: every ModuleInfo in these tests points into an OwnedModule buffer that
        // outlives this call.
        unsafe { select_candidate(modules, hints, min_size) }
    }

    fn fake_pe(size_of_image: u32, pdb_name: Option<&str>) -> Vec<u8> {
        let size = (size_of_image as usize).max(0x400);
        let mut bytes = vec![0u8; size];
        let e_lfanew = 0x80usize;
        bytes[0..2].copy_from_slice(&0x5a4du16.to_le_bytes());
        bytes[0x3c..0x40].copy_from_slice(&(e_lfanew as u32).to_le_bytes());
        bytes[e_lfanew..e_lfanew + 4].copy_from_slice(b"PE\0\0");
        let file_header = e_lfanew + 4;
        bytes[file_header + 2..file_header + 4].copy_from_slice(&0u16.to_le_bytes());
        bytes[file_header + 16..file_header + 18].copy_from_slice(&0xf0u16.to_le_bytes());
        let optional = file_header + 20;
        bytes[optional..optional + 2].copy_from_slice(&0x20bu16.to_le_bytes());
        bytes[optional + 56..optional + 60].copy_from_slice(&size_of_image.to_le_bytes());
        bytes[optional + 60..optional + 64].copy_from_slice(&0x400u32.to_le_bytes());
        bytes[optional + 108..optional + 112].copy_from_slice(&16u32.to_le_bytes());
        if let Some(pdb_name) = pdb_name {
            let debug = optional + 112 + 6 * 8;
            let debug_rva = 0x300u32;
            bytes[debug..debug + 4].copy_from_slice(&debug_rva.to_le_bytes());
            bytes[debug + 4..debug + 8].copy_from_slice(&28u32.to_le_bytes());
            let entry = debug_rva as usize;
            bytes[entry + 12..entry + 16].copy_from_slice(&2u32.to_le_bytes());
            let data_size = (24 + pdb_name.len() + 1) as u32;
            bytes[entry + 16..entry + 20].copy_from_slice(&data_size.to_le_bytes());
            let record_rva = 0x340u32;
            bytes[entry + 20..entry + 24].copy_from_slice(&record_rva.to_le_bytes());
            let record = record_rva as usize;
            bytes[record..record + 4].copy_from_slice(b"RSDS");
            bytes[record + 20..record + 24].copy_from_slice(&1u32.to_le_bytes());
            bytes[record + 24..record + 24 + pdb_name.len()].copy_from_slice(pdb_name.as_bytes());
            bytes[record + 24 + pdb_name.len()] = 0;
        }
        bytes
    }

    struct OwnedModule {
        bytes: Vec<u8>,
        name: String,
    }

    impl OwnedModule {
        fn info(&self) -> ModuleInfo {
            ModuleInfo {
                base: self.bytes.as_ptr(),
                size: self.bytes.len(),
                name: self.name.clone(),
            }
        }
    }

    fn module(name: &str, bytes: Vec<u8>) -> OwnedModule {
        OwnedModule {
            bytes,
            name: name.to_owned(),
        }
    }

    /// The name of the module chosen among `modules`, with `larp-image-` as the hint.
    fn chosen(modules: &[&OwnedModule], min_size: usize) -> Option<String> {
        let modules: Vec<_> = modules.iter().map(|module| module.info()).collect();
        select(&modules, &["larp-image-"], min_size).map(|image| image.module_name)
    }

    #[test]
    fn picks_the_codeview_match() {
        let game = module("renamed.dll", fake_pe(0x2000, Some(PDB_SUFFIX)));
        let other = module("other.dll", fake_pe(0x4000, None));
        assert_eq!(
            chosen(&[&other, &game], 0x1000).as_deref(),
            Some("renamed.dll")
        );
    }

    #[test]
    fn largest_eligible_candidate_wins() {
        let small = module("small.dll", fake_pe(0x2000, Some(PDB_SUFFIX)));
        let large = module("large.dll", fake_pe(0x4000, Some(PDB_SUFFIX)));
        let hinted = module("larp-image-abc.dll", fake_pe(0x3000, None));
        for order in [[&small, &hinted, &large], [&large, &hinted, &small]] {
            assert_eq!(chosen(&order, 0x1000).as_deref(), Some("large.dll"));
        }
    }

    #[test]
    fn rejects_candidate_below_64_mib() {
        assert_eq!(MIN_IMAGE_SIZE, 64 << 20);
        let floor = MIN_IMAGE_SIZE as u32;
        let below = module("game.dll", fake_pe(floor - 1, Some(PDB_SUFFIX)));
        assert_eq!(chosen(&[&below], MIN_IMAGE_SIZE), None);
        let at = module("game.dll", fake_pe(floor, Some(PDB_SUFFIX)));
        assert_eq!(chosen(&[&at], MIN_IMAGE_SIZE).as_deref(), Some("game.dll"));
    }

    #[test]
    fn hint_only_candidate_still_needs_the_size_check() {
        let hinted = module("Larp-Image-abc.dll", fake_pe(0x2000, None));
        assert_eq!(
            chosen(&[&hinted], 0x2000).as_deref(),
            Some("Larp-Image-abc.dll")
        );
        assert_eq!(chosen(&[&hinted], 0x2001), None);
    }

    #[test]
    fn ignores_wrong_suffix() {
        for pdb in ["something_else.pdb", "game_scarlett_master.pdb.bak"] {
            let other = module("game.dll", fake_pe(0x2000, Some(pdb)));
            assert_eq!(chosen(&[&other], 0x1000), None, "{pdb}");
        }
    }

    #[test]
    fn matches_pdb_suffix_case_insensitively() {
        let game = module(
            "game.dll",
            fake_pe(0x2000, Some("C:/x/Game_Scarlett_Master.PDB")),
        );
        assert_eq!(chosen(&[&game], 0x1000).as_deref(), Some("game.dll"));
    }

    #[test]
    fn rejects_truncated_headers() {
        let whole = fake_pe(0x2000, Some(PDB_SUFFIX));
        for len in [0, 0x20, 0x90, 0x100] {
            // With the hint, so that only the headers can turn it down.
            let cut = module("larp-image-abc.dll", whole[..len].to_vec());
            assert_eq!(chosen(&[&cut], 0), None, "{len:#x} bytes");
        }
    }

    #[test]
    fn rejects_rsds_outside_the_image() {
        let mut bytes = fake_pe(0x2000, Some(PDB_SUFFIX));
        // AddressOfRawData of the CodeView entry.
        bytes[0x314..0x318].copy_from_slice(&0x1ff0u32.to_le_bytes());
        assert_eq!(chosen(&[&module("game.dll", bytes)], 0x1000), None);
    }

    #[test]
    fn rejects_pdb_path_without_nul() {
        let mut bytes = fake_pe(0x2000, Some(PDB_SUFFIX));
        // SizeOfData of the CodeView entry ends right before the NUL.
        let len = 24 + PDB_SUFFIX.len() as u32;
        bytes[0x310..0x314].copy_from_slice(&len.to_le_bytes());
        assert_eq!(chosen(&[&module("game.dll", bytes)], 0x1000), None);
    }

    #[test]
    fn duplicate_candidate_is_dropped() {
        let game = module("game.dll", fake_pe(MIN_IMAGE_SIZE as u32, Some(PDB_SUFFIX)));
        let mut again = game.info();
        again.name = "again.dll".to_owned();
        let modules = vec![game.info(), again];
        // SAFETY: both point into `game`, which outlives the call.
        let found = unsafe { discover(Duration::ZERO, 1, || Ok(modules.clone())) };
        let found = found.expect("one image");
        assert_eq!(found.module_name, "game.dll");
        assert_eq!(found.base.cast_const(), game.bytes.as_ptr());
    }

    #[test]
    fn discovery_times_out_to_an_owned_error() {
        let other = module("other.dll", fake_pe(0x2000, None));
        let mut asked = 0;
        // SAFETY: the module points into `other`, which outlives the call.
        let found = unsafe {
            discover(Duration::ZERO, 3, || {
                asked += 1;
                Ok(vec![other.info()])
            })
        };
        let error: Box<dyn std::error::Error + Send + 'static> =
            Box::new(found.expect_err("no image"));
        assert_eq!(error.to_string(), "game image not found after 3 attempts");
        assert_eq!(asked, 3);
    }
}
