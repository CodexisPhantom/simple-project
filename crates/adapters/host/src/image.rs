//! Game image discovery by content (ADR-0022, game-adapter.md §5).
//!
//! The worker polls `EnumProcessModules` every 100 ms for up to 6000 attempts. A module is a
//! candidate when its CodeView `RSDS` PDB path ends in `game_scarlett_master.pdb`
//! (ASCII-case-insensitive) or its base name starts with a profile hint. Hints only add
//! candidates: the largest valid candidate must still be at least 64 MiB.

use std::time::Duration;

use sixm_gta6::image::Image;
use windows_sys::Win32::Foundation::{BOOL, HMODULE};
use windows_sys::Win32::System::ProcessStatus::{
    EnumProcessModules, GetModuleBaseNameW, GetModuleInformation, MODULEINFO,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::error::{Error, Result, last_error};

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

const MAX_MODULES: usize = 4096;
const MODULE_NAME_UNITS: usize = 1024;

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

/// Enumerate loaded modules of the current process.
pub fn enumerate_modules() -> Result<Vec<ModuleInfo>> {
    // SAFETY: GetCurrentProcess returns the pseudo-handle of the calling process and needs no
    // cleanup.
    let process = unsafe { GetCurrentProcess() };
    let mut capacity = 256usize;
    loop {
        let mut modules = vec![0 as HMODULE; capacity];
        let bytes = u32::try_from(modules.len() * std::mem::size_of::<HMODULE>())
            .map_err(|_| Error::Unavailable("module list size does not fit in u32"))?;
        let mut needed: u32 = 0;
        // SAFETY: `modules` is writable for `bytes` bytes and `needed` is a valid out pointer.
        let ok: BOOL =
            unsafe { EnumProcessModules(process, modules.as_mut_ptr(), bytes, &mut needed) };
        if ok == 0 {
            return Err(last_error("EnumProcessModules"));
        }
        let count = needed as usize / std::mem::size_of::<HMODULE>();
        if count > modules.len() && capacity < MAX_MODULES {
            capacity = count.max(capacity * 2).min(MAX_MODULES);
            continue;
        }
        modules.truncate(count.min(modules.len()));
        let mut infos = Vec::with_capacity(modules.len());
        for module in modules {
            let mut info: MODULEINFO = unsafe {
                // SAFETY: MODULEINFO is a plain C struct; zeroing is a valid initial value for
                // GetModuleInformation to overwrite.
                std::mem::zeroed()
            };
            // SAFETY: `module` is a handle from EnumProcessModules, `info` is valid writable
            // storage of the declared size.
            let ok = unsafe {
                GetModuleInformation(
                    process,
                    module,
                    &mut info,
                    std::mem::size_of::<MODULEINFO>() as u32,
                )
            };
            if ok == 0 {
                continue;
            }
            let name = module_base_name(process, module);
            infos.push(ModuleInfo {
                base: info.lpBaseOfDll as *const u8,
                size: info.SizeOfImage as usize,
                name,
            });
        }
        return Ok(infos);
    }
}

fn module_base_name(process: windows_sys::Win32::Foundation::HANDLE, module: HMODULE) -> String {
    let mut buffer = [0u16; MODULE_NAME_UNITS];
    // SAFETY: the buffer is valid for MODULE_NAME_UNITS UTF-16 units and the module handle
    // came from EnumProcessModules.
    let len =
        unsafe { GetModuleBaseNameW(process, module, buffer.as_mut_ptr(), buffer.len() as u32) };
    let len = (len as usize).min(buffer.len());
    String::from_utf16_lossy(&buffer[..len])
}

/// Poll for the game image until one candidate is found or the retry budget runs out.
pub fn discover(poll: Duration, attempts: u32) -> Result<GameImage> {
    let attempts = attempts.max(1);
    for attempt in 0..attempts {
        let modules = enumerate_modules()?;
        // SAFETY: `enumerate_modules` returns bases and sizes from `GetModuleInformation` for
        // modules mapped in the current process; the selection call completes immediately.
        let candidate = unsafe { select_candidate(&modules, IMAGE_NAME_HINTS, MIN_IMAGE_SIZE) };
        if let Some(candidate) = candidate {
            return Ok(candidate);
        }
        if attempt + 1 < attempts {
            std::thread::sleep(poll);
        }
    }
    Err(Error::ImageNotFound { attempts })
}

/// Poll with the documented 100 ms × 6000 budget.
pub fn discover_default() -> Result<GameImage> {
    discover(POLL_INTERVAL, MAX_ATTEMPTS)
}

#[cfg(test)]
mod tests {
    use super::{GameImage, ModuleInfo, pdb_suffix_matches, select_candidate};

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

    #[test]
    fn picks_the_codeview_match_and_largest_candidate() {
        let small = OwnedModule {
            bytes: fake_pe(0x2000, Some("game_scarlett_master.pdb")),
            name: "renamed-by-layer.dll".to_owned(),
        };
        let large = OwnedModule {
            bytes: fake_pe(0x4000, Some("GAME_SCARLETT_MASTER.PDB")),
            name: "other-layer-name.dll".to_owned(),
        };
        let hint = OwnedModule {
            bytes: fake_pe(0x3000, None),
            name: "larp-image-abc.dll".to_owned(),
        };
        let hint_small = OwnedModule {
            bytes: fake_pe(0x1000, None),
            name: "darner-image-abc.dll".to_owned(),
        };
        let modules = [small.info(), hint.info(), large.info(), hint_small.info()];
        let selected =
            select(&modules, &["larp-image-", "victory-image-"], 0x1000).expect("candidate");
        assert_eq!(selected.module_name, "other-layer-name.dll");
        assert_eq!(selected.size, 0x4000);
    }

    #[test]
    fn rejects_below_the_size_floor() {
        let module = OwnedModule {
            bytes: fake_pe(0x2000, Some("game_scarlett_master.pdb")),
            name: "game.dll".to_owned(),
        };
        let modules = [module.info()];
        assert!(select(&modules, &[], 0x2000).is_some());
        assert!(select(&modules, &[], 0x2001).is_none());
    }

    #[test]
    fn requires_pdb_suffix_or_name_hint() {
        let other = OwnedModule {
            bytes: fake_pe(0x2000, Some("something_else.pdb")),
            name: "not-a-hint.exe".to_owned(),
        };
        let hint = OwnedModule {
            bytes: fake_pe(0x2000, None),
            name: "Victory-Image-deadbeef.dll".to_owned(),
        };
        let modules = [other.info(), hint.info()];
        let selected = select(&modules, &["victory-image-"], 0x1000).expect("hint candidate");
        assert_eq!(selected.module_name, "Victory-Image-deadbeef.dll");
        assert!(pdb_suffix_matches("C:/x/Game_Scarlett_Master.PDB"));
        assert!(!pdb_suffix_matches("game_scarlett_master.pdb.bak"));
        assert!(!pdb_suffix_matches("other_game_scarlett_master.pdb.bak"));
    }
}
