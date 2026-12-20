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

    const TEXT_START: u32 = 0x1000;
    const TEXT_END: u32 = 0x5000;

    fn write_probe(pe: &mut TestPe, begin: u32) {
        let offset = begin as usize;
        pe.bytes[offset..offset + 4].copy_from_slice(&[0x83, 0x79, 0x10, 0x00]);
    }

    fn write_cold(pe: &mut TestPe, target: u32, rex: u8, mov: u8, id: u64) {
        let offset = target as usize;
        pe.bytes[offset] = rex;
        pe.bytes[offset + 1] = mov;
        pe.bytes[offset + 2..offset + 10].copy_from_slice(&id.to_le_bytes());
    }

    #[test]
    fn synthetic_image_binds_and_unbinds() {
        let mut pe = TestPe::new(0x8000);
        pe.set_code_view([0x5a; 16], 1, "X:/build/game_scarlett_master.pdb");

        // Function 1: probe, js rel8 to cold block, 48 B8 mov r64, imm64.
        let begin1 = 0x1100u32;
        write_probe(&mut pe, begin1);
        pe.bytes[(begin1 + 4) as usize] = 0x78;
        let target1 = 0x1800u32;
        let rel8 = (target1 as i64 - (begin1 as i64 + 6)) as i8;
        pe.bytes[(begin1 + 5) as usize] = rel8 as u8;
        write_cold(&mut pe, target1, 0x48, 0xb8, 0x1111_2222_3333_4444);

        // Function 2: probe, js rel32 to cold block, 49 BF mov r64, imm64.
        let begin2 = 0x1300u32;
        write_probe(&mut pe, begin2);
        pe.bytes[(begin2 + 4) as usize] = 0x0f;
        pe.bytes[(begin2 + 5) as usize] = 0x88;
        let target2 = 0x1900u32;
        let rel32 = (target2 as i64 - (begin2 as i64 + 10)) as i32;
        pe.bytes[(begin2 + 6) as usize..(begin2 + 10) as usize]
            .copy_from_slice(&rel32.to_le_bytes());
        write_cold(&mut pe, target2, 0x49, 0xbf, 0x5555_6666_7777_8888);

        // Function 3 duplicates id 1 and must unbind it permanently.
        let begin3 = 0x1500u32;
        write_probe(&mut pe, begin3);
        pe.bytes[(begin3 + 4) as usize] = 0x78;
        let target3 = 0x1a00u32;
        let rel8_3 = (target3 as i64 - (begin3 as i64 + 6)) as i8;
        pe.bytes[(begin3 + 5) as usize] = rel8_3 as u8;
        write_cold(&mut pe, target3, 0x48, 0xb8, 0x1111_2222_3333_4444);

        // Function 4 branches outside .text to a cold block that must be ignored.
        let begin4 = 0x1700u32;
        write_probe(&mut pe, begin4);
        pe.bytes[(begin4 + 4) as usize] = 0x0f;
        pe.bytes[(begin4 + 5) as usize] = 0x88;
        let target4 = 0x5800u32;
        let rel32_4 = (target4 as i64 - (begin4 as i64 + 10)) as i32;
        pe.bytes[(begin4 + 6) as usize..(begin4 + 10) as usize]
            .copy_from_slice(&rel32_4.to_le_bytes());
        write_cold(&mut pe, target4, 0x48, 0xb8, 0x9999_aaaa_bbbb_cccc);

        // Function 5 targets a cold block too close to the end of .text.
        let begin5 = 0x1b00u32;
        write_probe(&mut pe, begin5);
        pe.bytes[(begin5 + 4) as usize] = 0x0f;
        pe.bytes[(begin5 + 5) as usize] = 0x88;
        let target5 = TEXT_END - 16;
        let rel32_5 = (target5 as i64 - (begin5 as i64 + 10)) as i32;
        pe.bytes[(begin5 + 6) as usize..(begin5 + 10) as usize]
            .copy_from_slice(&rel32_5.to_le_bytes());
        write_cold(&mut pe, target5, 0x48, 0xb8, 0xdddd_eeee_ffff_0000);

        let entries = [
            (begin1, begin1 + 0x60),
            (begin2, begin2 + 0x60),
            (begin3, begin3 + 0x60),
            (begin4, begin4 + 0x60),
            (begin5, begin5 + 0x60),
        ];
        for (index, &(begin, end)) in entries.iter().enumerate() {
            write_runtime_function(&mut pe, index, begin, end);
        }
        pe.set_exception_directory(exception_dir_rva(), (entries.len() * 12) as u32);

        let image = pe.image();
        let bindings = scan(&image, &ScanParams::DEFAULT).expect("scan");
        let base = image.base() as usize;

        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings.get(0x1111_2222_3333_4444), None);
        assert_eq!(
            bindings.get(0x5555_6666_7777_8888),
            Some((base + begin2 as usize) as *const ())
        );
        assert_eq!(bindings.get(0x9999_aaaa_bbbb_cccc), None);
        assert_eq!(bindings.get(0xdddd_eeee_ffff_0000), None);
        assert!(TEXT_START < begin1 && begin1 < TEXT_END);
    }

    #[test]
    fn binding_is_permanent_after_a_duplicate() {
        let mut bindings = Bindings::new();
        let first = 0x10usize as *const ();
        let second = 0x20usize as *const ();
        assert!(bindings.bind(7, first));
        assert_eq!(bindings.get(7), Some(first));
        assert!(!bindings.bind(7, second));
        assert_eq!(bindings.get(7), None);
        assert!(!bindings.bind(7, first));
        assert_eq!(bindings.get(7), None);
        assert_eq!(bindings.len(), 0);
    }

    #[test]
    fn huge_cold_block_min_is_ignored_without_overflow() {
        let mut pe = TestPe::new(0x8000);
        pe.set_code_view([0x5a; 16], 1, "X:/build/game_scarlett_master.pdb");
        let begin = 0x1100u32;
        write_probe(&mut pe, begin);
        pe.bytes[(begin + 4) as usize] = 0x78;
        let target = 0x1800u32;
        let rel8 = (target as i64 - (begin as i64 + 6)) as i8;
        pe.bytes[(begin + 5) as usize] = rel8 as u8;
        write_cold(&mut pe, target, 0x48, 0xb8, 0x1111_2222_3333_4444);
        write_runtime_function(&mut pe, 0, begin, begin + 0x60);
        pe.set_exception_directory(exception_dir_rva(), 12);

        let params = ScanParams {
            cold_block_min: usize::try_from(i64::MAX).expect("64-bit usize"),
            ..ScanParams::DEFAULT
        };
        let bindings = scan(&pe.image(), &params).expect("huge cold_block_min must not panic");
        assert!(bindings.is_empty());
    }

    #[test]
    fn skipped_functions_do_not_bind() {
        let mut pe = TestPe::new(0x8000);
        pe.set_code_view([0x5a; 16], 1, "X:/build/game_scarlett_master.pdb");
        let short = 0x1100u32;
        write_probe(&mut pe, short);
        pe.bytes[(short + 4) as usize] = 0x78;
        pe.bytes[(short + 5) as usize] = 0x70;
        write_runtime_function(&mut pe, 0, short, short + 0x0f);
        pe.set_exception_directory(exception_dir_rva(), 12);
        let bindings = scan(&pe.image(), &ScanParams::DEFAULT).expect("scan");
        assert!(bindings.is_empty());
    }
}
