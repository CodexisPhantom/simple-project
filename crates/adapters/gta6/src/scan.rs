//! The `.pdata` native-table scan (game-adapter.md §8).
//!
//! Native handlers open with `cmp dword [rcx+10h], 0` and a `js` into a cold block that writes
//! the handler's 64-bit id with `mov r64, imm64`. Walking `RUNTIME_FUNCTION[]` and reading that
//! immediate binds native ids to handler addresses without any table in the image. A second
//! sighting of the same id makes it permanently ambiguous and unbound.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use crate::error::{Error, Result};
use crate::image::Image;
use crate::memory;

const RUNTIME_FUNCTION_LEN: usize = 12;
const JS_REL8: u8 = 0x78;
const JS_REL32: u8 = 0x0f;
const JS_REL32_OPCODE: u8 = 0x88;
const REX_W: u8 = 0x48;
const REX_W_B: u8 = 0x49;
const MOV_IMM64_FIRST: u8 = 0xb8;
const MOV_IMM64_LAST: u8 = 0xbf;

/// The `[scan]` constants from build data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanParams {
    /// Functions shorter than this are skipped.
    pub min_function_len: usize,
    /// The four bytes of the `argc` probe instruction.
    pub argc_probe: [u8; 4],
    /// Bytes of each function searched for the probe.
    pub argc_probe_window: usize,
    /// Offset from the probe start where the branch search ends.
    pub branch_window: usize,
    /// Bytes of the cold block searched for `mov r64, imm64`.
    pub id_window: usize,
    /// Minimum bytes that must remain in `.text` for a cold block.
    pub cold_block_min: usize,
}

impl ScanParams {
    /// The initial 1.0.2.1 constants from game-adapter.md §7.2 (derived from ViceHook; in-game
    /// verification pending).
    pub const DEFAULT: Self = Self {
        min_function_len: 16,
        argc_probe: [0x83, 0x79, 0x10, 0x00],
        argc_probe_window: 80,
        branch_window: 16,
        id_window: 14,
        cold_block_min: 24,
    };
}

#[derive(Clone, Copy, Debug)]
enum Binding {
    Bound(*const ()),
    Ambiguous,
}

/// Native id to handler bindings produced by [`scan`].
#[derive(Debug, Default)]
pub struct Bindings {
    entries: HashMap<u64, Binding>,
}

impl Bindings {
    /// An empty binding map.
    pub fn new() -> Self {
        Self::default()
    }

    /// The handler bound to `id`, or `None` when absent or ambiguous.
    pub fn get(&self, id: u64) -> Option<*const ()> {
        match self.entries.get(&id) {
            Some(Binding::Bound(handler)) => Some(*handler),
            _ => None,
        }
    }

    /// Bind `id` to `handler`; a second sighting of the same id unbinds it permanently.
    pub fn bind(&mut self, id: u64, handler: *const ()) -> bool {
        match self.entries.entry(id) {
            Entry::Vacant(vacant) => {
                vacant.insert(Binding::Bound(handler));
                true
            }
            Entry::Occupied(mut occupied) => {
                *occupied.get_mut() = Binding::Ambiguous;
                false
            }
        }
    }

    /// Every bound id with its handler, in no order.
    pub fn iter(&self) -> impl Iterator<Item = (u64, *const ())> + '_ {
        self.entries
            .iter()
            .filter_map(|(id, binding)| match binding {
                Binding::Bound(handler) => Some((*id, *handler)),
                Binding::Ambiguous => None,
            })
    }

    /// Number of currently bound ids (ambiguous ids are not counted).
    pub fn len(&self) -> usize {
        self.entries
            .values()
            .filter(|binding| matches!(binding, Binding::Bound(_)))
            .count()
    }

    /// Whether no id is bound.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Walk the exception directory of `image` and bind every native id found with `params`.
pub fn scan(image: &Image, params: &ScanParams) -> Result<Bindings> {
    let mut bindings = Bindings::new();
    let Some(text) = image.text_section() else {
        return Ok(bindings);
    };
    let text_start = text.virtual_address as usize;
    let text_len = text.virtual_size as usize;
    let text_end = text_start
        .checked_add(text_len)
        .ok_or(Error::InvalidImage {
            reason: ".text range overflow",
        })?;
    if text_end > image.size_of_image() {
        return Err(Error::InvalidImage {
            reason: ".text extends past the image",
        });
    }
    let text_bytes = image.bytes_at(text_start, text_len)?;

    let (exception_rva, exception_size) = image.exception_directory();
    if exception_rva == 0 || exception_size < RUNTIME_FUNCTION_LEN as u32 {
        return Ok(bindings);
    }
    let exception_start = exception_rva as usize;
    let exception_len = exception_size as usize;
    let exception_end = exception_start
        .checked_add(exception_len)
        .ok_or(Error::ImageRange {
            offset: exception_start,
            len: exception_len,
            size: image.size_of_image(),
        })?;
    if exception_end > image.size_of_image() {
        return Err(Error::ImageRange {
            offset: exception_start,
            len: exception_len,
            size: image.size_of_image(),
        });
    }
    let _ = memory::image_range(image.size_of_image(), exception_start, exception_len)?;
    let entries = image.bytes_at(exception_start, exception_len)?;

    for entry in entries.as_chunks::<RUNTIME_FUNCTION_LEN>().0 {
        let begin = u32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]]);
        let end = u32::from_le_bytes([entry[4], entry[5], entry[6], entry[7]]);
        let Some(length) = end.checked_sub(begin) else {
            continue;
        };
        if (begin as usize) < text_start
            || (end as usize) > text_end
            || (length as usize) < params.min_function_len
        {
            continue;
        }
        let relative = begin as usize - text_start;
        let function = &text_bytes[relative..relative + length as usize];

        let search_len = function.len().min(params.argc_probe_window);
        let Some(probe_offset) = (0..search_len.saturating_sub(3))
            .find(|&offset| function[offset..offset + 4] == params.argc_probe)
        else {
            continue;
        };

        let Some(target) = branch_target(function, begin, probe_offset, params) else {
            continue;
        };
        let Ok(target) = usize::try_from(target) else {
            continue;
        };
        let Some(cold_end_rva) = target.checked_add(params.cold_block_min) else {
            continue;
        };
        if target < text_start || cold_end_rva > text_end {
            continue;
        }
        let cold_start = target - text_start;
        let cold_end = cold_end_rva - text_start;
        let cold_block = &text_bytes[cold_start..cold_end];
        let Some(id) = cold_block_id(cold_block, params.id_window) else {
            continue;
        };
        let handler = (image.base() as usize + begin as usize) as *const ();
        bindings.bind(id, handler);
    }
    Ok(bindings)
}

fn branch_target(
    function: &[u8],
    begin: u32,
    probe_offset: usize,
    params: &ScanParams,
) -> Option<i64> {
    let limit = probe_offset
        .saturating_add(params.branch_window)
        .min(function.len());
    let mut offset = probe_offset + 4;
    while offset < limit {
        if function[offset] == JS_REL8 && offset + 2 <= function.len() {
            let displacement = function[offset + 1] as i8 as i64;
            return Some(begin as i64 + offset as i64 + 2 + displacement);
        }
        if function[offset] == JS_REL32
            && offset + 1 < function.len()
            && function[offset + 1] == JS_REL32_OPCODE
            && offset + 6 <= function.len()
        {
            let displacement = i32::from_le_bytes([
                function[offset + 2],
                function[offset + 3],
                function[offset + 4],
                function[offset + 5],
            ]) as i64;
            return Some(begin as i64 + offset as i64 + 6 + displacement);
        }
        offset += 1;
    }
    None
}

fn cold_block_id(cold_block: &[u8], id_window: usize) -> Option<u64> {
    let window = id_window.min(cold_block.len());
    for offset in 0..window {
        if offset + 10 > cold_block.len() {
            break;
        }
        let first = cold_block[offset];
        let second = cold_block[offset + 1];
        if (first == REX_W || first == REX_W_B)
            && (MOV_IMM64_FIRST..=MOV_IMM64_LAST).contains(&second)
        {
            let immediate = [
                cold_block[offset + 2],
                cold_block[offset + 3],
                cold_block[offset + 4],
                cold_block[offset + 5],
                cold_block[offset + 6],
                cold_block[offset + 7],
                cold_block[offset + 8],
                cold_block[offset + 9],
            ];
            return Some(u64::from_le_bytes(immediate));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{Bindings, ScanParams, scan};
    use crate::test_support::{TestPe, exception_dir_rva, write_runtime_function};

    const TEXT_END: u32 = 0x5000;
    const ID: u64 = 0x1111_2222_3333_4444;
    /// Where the function under test starts.
    const BEGIN: u32 = 0x1100;
    const COLD: u32 = 0x1150;
    const REL8: &[u8] = &[0x78];
    const REL32: &[u8] = &[0x0f, 0x88];
    const RAX: [u8; 2] = [0x48, 0xb8];
    const R15: [u8; 2] = [0x49, 0xbf];

    /// A synthetic image, one function after the other.
    struct Handlers {
        pe: TestPe,
        count: usize,
    }

    impl Handlers {
        fn new() -> Self {
            let pe = TestPe::new(0x8000);
            Self { pe, count: 0 }
        }

        /// A handler at `begin` that branches with `js` to `cold`, where `mov` loads `id`.
        fn native(&mut self, begin: u32, js: &[u8], cold: u32, mov: [u8; 2], id: u64) {
            let at = begin as usize;
            self.pe.bytes[at..at + 4].copy_from_slice(&ScanParams::DEFAULT.argc_probe);
            self.pe.bytes[at + 4..at + 4 + js.len()].copy_from_slice(js);
            let displacement = at + 4 + js.len();
            let len = if js == REL8 { 1 } else { 4 };
            let relative = i64::from(cold) - (displacement + len) as i64;
            self.pe.bytes[displacement..displacement + len]
                .copy_from_slice(&relative.to_le_bytes()[..len]);
            let cold = cold as usize;
            self.pe.bytes[cold..cold + 2].copy_from_slice(&mov);
            self.pe.bytes[cold + 2..cold + 10].copy_from_slice(&id.to_le_bytes());
            self.function(begin, begin + 0x40);
        }

        /// An entry of the exception directory.
        fn function(&mut self, begin: u32, end: u32) {
            write_runtime_function(&mut self.pe, self.count, begin, end);
            self.count += 1;
        }

        fn scan(&mut self) -> Bindings {
            self.scan_with(&ScanParams::DEFAULT)
        }

        fn scan_with(&mut self, params: &ScanParams) -> Bindings {
            let size = (self.count * 12) as u32;
            self.pe.set_exception_directory(exception_dir_rva(), size);
            scan(&self.pe.image(), params).expect("scan")
        }

        fn at(&self, begin: u32) -> *const () {
            (self.pe.bytes.as_ptr() as usize + begin as usize) as *const ()
        }
    }

    #[test]
    fn binds_a_valid_entry() {
        let mut handlers = Handlers::new();
        handlers.native(BEGIN, REL8, COLD, RAX, ID);
        let bindings = handlers.scan();
        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings.get(ID), Some(handlers.at(BEGIN)));
        assert_eq!(bindings.get(ID + 1), None);
    }

    #[test]
    fn skips_short_function() {
        for (len, bound) in [(15, 0), (16, 1)] {
            let mut handlers = Handlers::new();
            handlers.native(BEGIN, REL8, COLD, RAX, ID);
            write_runtime_function(&mut handlers.pe, 0, BEGIN, BEGIN + len);
            assert_eq!(handlers.scan().len(), bound, "{len} bytes");
        }
    }

    #[test]
    fn skips_entry_outside_text() {
        let mut handlers = Handlers::new();
        handlers.native(BEGIN, REL8, COLD, RAX, ID);
        handlers.function(0x0800, 0x0900);
        handlers.function(TEXT_END - 0x20, TEXT_END + 0x20);
        handlers.function(TEXT_END + 0x100, TEXT_END + 0x200);
        handlers.function(BEGIN + 0x40, BEGIN);
        assert_eq!(handlers.scan().len(), 1, "only the good one");
    }

    #[test]
    fn follows_js_rel8() {
        // Back and forth.
        for cold in [BEGIN - 0x40, BEGIN + 0x70] {
            let mut handlers = Handlers::new();
            handlers.native(BEGIN, REL8, cold, RAX, ID);
            assert!(handlers.scan().get(ID).is_some(), "{cold:#x}");
        }
    }

    #[test]
    fn follows_js_rel32() {
        for cold in [BEGIN - 0x40, 0x4000] {
            let mut handlers = Handlers::new();
            handlers.native(BEGIN, REL32, cold, RAX, ID);
            assert!(handlers.scan().get(ID).is_some(), "{cold:#x}");
        }
    }

    #[test]
    fn reads_mov_r64_imm64_48_b8() {
        let mut handlers = Handlers::new();
        handlers.native(BEGIN, REL8, COLD, RAX, u64::MAX - 1);
        assert!(handlers.scan().get(u64::MAX - 1).is_some());
    }

    #[test]
    fn reads_mov_r64_imm64_49_bf() {
        let mut handlers = Handlers::new();
        handlers.native(BEGIN, REL8, COLD, R15, ID);
        assert!(handlers.scan().get(ID).is_some());

        // Neither a 32-bit move nor another opcode is one.
        for mov in [[0x41, 0xb8], [0x48, 0xc0]] {
            let mut handlers = Handlers::new();
            handlers.native(BEGIN, REL8, COLD, mov, ID);
            assert!(handlers.scan().is_empty(), "{mov:x?}");
        }
    }

    #[test]
    fn duplicate_id_ends_up_unbound() {
        let mut handlers = Handlers::new();
        for (begin, id) in [(BEGIN, ID), (0x1300, ID), (0x1500, 7), (0x1700, ID)] {
            handlers.native(begin, REL8, begin + 0x50, RAX, id);
        }
        let bindings = handlers.scan();
        assert_eq!(bindings.get(ID), None, "also after the third");
        assert_eq!(bindings.len(), 1);
    }

    #[test]
    fn cold_block_too_close_to_text_end_is_skipped() {
        let min = ScanParams::DEFAULT.cold_block_min as u32;
        for (cold, bound) in [(TEXT_END - min, 1), (TEXT_END - min + 1, 0), (0x5800, 0)] {
            let mut handlers = Handlers::new();
            handlers.native(BEGIN, REL32, cold, RAX, ID);
            assert_eq!(handlers.scan().len(), bound, "{cold:#x}");
        }
    }

    #[test]
    fn huge_cold_block_min_is_ignored_without_overflow() {
        let mut handlers = Handlers::new();
        handlers.native(BEGIN, REL8, COLD, RAX, ID);
        let params = ScanParams {
            cold_block_min: usize::MAX,
            ..ScanParams::DEFAULT
        };
        assert!(handlers.scan_with(&params).is_empty());
    }
}
