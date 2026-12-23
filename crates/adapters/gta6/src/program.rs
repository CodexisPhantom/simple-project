//! The script program that runs on this thread: its task types and its strong handles
//! (game-adapter.md §14).
//!
//! Nothing here is kept from one tick to the next. The game moves and ends its programs, and a token
//! of the wrong program crashes it later instead of now. Addresses are summed with `wrapping_add`:
//! what the game says may be anything, and a wrong sum is a read that is refused.

use crate::build_data::{MAX_TYPE_RECORD, ProgramData};
use crate::error::{Error, Result};
use crate::memory::Memory;
use crate::raw::Process;

/// Type ranges a program has at most. A larger count is not a count.
const MAX_RANGES: u32 = 64;
/// Type records read at once.
const RECORDS: usize = 32;
/// Room for them.
const RECORD_BYTES: usize = RECORDS * MAX_TYPE_RECORD;
/// The bits of a strong slot that are the address. The rest counts the references.
const ADDRESS: usize = 0x00ff_ffff_ffff_ffff;

/// The script program of the running game thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Program {
    /// Thread block of the game.
    block: usize,
    program: usize,
}

impl Program {
    /// Finds it. The slot of the game in the thread local storage is whatever Windows gave the
    /// image, so each is tried, the one that answered last time (`slot`) first.
    pub fn current(
        process: &impl Process,
        memory: &mut Memory,
        layout: &ProgramData,
        slot: &mut Option<usize>,
    ) -> Result<Self> {
        let all = 0..layout.tls_slot_max;
        for index in slot.iter().copied().chain(all) {
            if let Some(found) = Self::through(process, memory, layout, index) {
                if *slot != Some(index) {
                    tracing::info!(slot = index, "thread local storage slot of the game");
                    *slot = Some(index);
                }
                return Ok(found);
            }
        }
        Err(Error::NoProgram)
    }

    /// The program behind one slot, if it is the slot of the game.
    fn through(
        process: &impl Process,
        memory: &mut Memory,
        layout: &ProgramData,
        slot: usize,
    ) -> Option<Self> {
        // Slots of others hold anything, so nothing here is worth a line in the log.
        let mut pointer = |at: usize| {
            let is_readable = memory.region_readable(process, at, 8);
            let read = is_readable.then(|| memory.read_pointer(process, at).ok())?;
            read.filter(|read| *read != 0)
        };
        let block = pointer(process.thread_slots().wrapping_add(slot * 8))?;
        let context = pointer(block.wrapping_add(layout.context_offset))?;
        let vtable = pointer(context)?;
        if !memory.is_image(vtable) {
            return None;
        }
        let getter = memory.read_pointer(process, vtable.wrapping_add(layout.getter_offset));
        let getter = getter.ok().filter(|getter| memory.is_image(*getter))?;
        // SAFETY: an object of the game whose vtable is in the image, and its own function. This is
        // the thread of the script that the context belongs to.
        let program = unsafe { process.call(getter, context, 0) };
        let found = Self { block, program };
        let is_program = program != 0
            && memory.region_readable(process, program.wrapping_add(layout.type_count_offset), 16)
            && found.ranges(process, memory, layout).is_ok();
        is_program.then_some(found)
    }

    /// Number and address of the type ranges.
    fn ranges(
        &self,
        process: &impl Process,
        memory: &mut Memory,
        layout: &ProgramData,
    ) -> Result<(usize, usize)> {
        let count =
            memory.read_u32(process, self.program.wrapping_add(layout.type_count_offset))?;
        let table =
            memory.read_pointer(process, self.program.wrapping_add(layout.type_table_offset))?;
        if count == 0 || count > MAX_RANGES || table == 0 {
            return Err(Error::NoProgram);
        }
        Ok((count as usize, table))
    }

    /// The token this program has for the task type `hash`. `None` when it has none: then the type
    /// may not be created from it. A range that cannot be read is an error only if no other has the
    /// type.
    pub fn task_token(
        &self,
        process: &impl Process,
        memory: &mut Memory,
        layout: &ProgramData,
        hash: u64,
    ) -> Result<Option<u32>> {
        let (count, table) = self.ranges(process, memory, layout)?;
        let mut unreadable = None;
        for index in 0..count {
            let entry = table.wrapping_add(index * layout.type_entry_size);
            match token_in(process, memory, layout, entry, hash) {
                Ok(None) => {}
                Ok(found) => return Ok(found),
                Err(error) => unreadable = Some(error),
            }
        }
        unreadable.map_or(Ok(None), Err)
    }

    /// Where the object of a strong handle is now: the game moves its objects. `None` for a handle
    /// that has none.
    pub fn resolve_strong(
        &self,
        process: &impl Process,
        memory: &mut Memory,
        layout: &ProgramData,
        handle: u32,
    ) -> Option<usize> {
        let mut read = || {
            let table = memory
                .read_pointer(process, self.block.wrapping_add(layout.strong_table_offset))?;
            let slots =
                memory.read_pointer(process, table.wrapping_add(layout.strong_slots_offset))?;
            let stride =
                memory.read_u32(process, table.wrapping_add(layout.strong_stride_offset))?;
            let slot = (handle >> 4 & 0x00ff_ffff) as usize * stride as usize;
            memory.read_pointer(process, slots.wrapping_add(slot))
        };
        let object = read().ok()? & ADDRESS;
        (handle != 0 && object != 0).then_some(object)
    }
}

/// The token of `hash` in the type range at `entry`: `{module, ?, first token, end}`.
fn token_in(
    process: &impl Process,
    memory: &mut Memory,
    layout: &ProgramData,
    entry: usize,
    hash: u64,
) -> Result<Option<u32>> {
    let module = memory.read_pointer(process, entry)?;
    let first = memory.read_u32(process, entry.wrapping_add(16))?;
    let end = memory.read_u32(process, entry.wrapping_add(20))?;
    let at = memory.read_pointer(process, module.wrapping_add(layout.type_module_records))?;
    let record_size = layout.type_record_size;
    let mut records = [0; RECORD_BYTES];
    for token in (first..end).step_by(RECORDS) {
        let some = ((end - token) as usize).min(RECORDS);
        let records = &mut records[..some * record_size];
        let offset = (token - first) as usize * record_size;
        memory.read_bytes(process, at.wrapping_add(offset), records)?;
        let hashes = records.chunks_exact(record_size);
        let mut hashes = hashes.map(|record| &record[layout.type_hash_offset..][..8]);
        if let Some(found) = hashes.position(|it| it == hash.to_le_bytes()) {
            return Ok(Some(token + found as u32));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use crate::error::Error;
    use crate::test_support::script::{self, Script};

    #[test]
    fn the_program_is_found_through_whatever_slot_the_game_has() {
        for slot in [0, 16, 127] {
            let mut script = Script::new(slot);
            script.program().expect("it runs");
            assert_eq!(script.slot, Some(slot));
        }
        let mut script = Script::new(128);
        let error = script.program().expect_err("beyond the last");
        assert!(matches!(error, Error::NoProgram), "{error}");
    }

    #[test]
    fn a_program_is_only_asked_of_an_object_of_the_game() {
        let mut script = Script::new(3);
        script.process.write_u64(script::CONTEXT, script::HEAP);
        assert!(script.program().is_err(), "a vtable on the heap");
        assert_eq!(script.process.calls(), 0);
    }

    #[test]
    fn program_lookup_returns_none_for_an_absent_type_hash() {
        let mut script = Script::new(3);
        let program = script.program().expect("it runs");
        assert_eq!(script.token(program, 0xdead).expect("a table"), None);
    }

    #[test]
    fn a_token_counts_on_from_the_first_of_its_range() {
        let mut script = Script::new(3);
        let program = script.program().expect("it runs");
        for (hash, token) in [
            (script::hash(0, 0), script::FIRST_TOKENS[0]),
            (script::hash(0, 99), script::FIRST_TOKENS[0] + 99),
            (script::hash(1, 40), script::FIRST_TOKENS[1] + 40),
        ] {
            assert_eq!(script.token(program, hash).expect("a table"), Some(token));
        }
    }

    #[test]
    fn a_broken_type_range_only_loses_its_own_types() {
        let mut script = Script::new(3);
        let program = script.program().expect("it runs");
        for module in [0x10, usize::MAX] {
            script.process.write_u64(script::TYPES, module);
            let error = script.token(program, script::hash(0, 0));
            assert!(matches!(error, Err(Error::BadRead { .. })), "{error:?}");
            let other = script.token(program, script::hash(1, 0)).expect("whole");
            assert_eq!(other, Some(script::FIRST_TOKENS[1]));
        }
    }

    #[test]
    fn a_strong_handle_leads_to_where_the_object_is_now() {
        let mut script = Script::new(3);
        let program = script.program().expect("it runs");
        let handle = script.pin(0x5000_1000);
        assert_eq!(script.resolve(program, handle), Some(0x5000_1000));
        script.move_object(handle, 0x5000_2000);
        assert_eq!(script.resolve(program, handle), Some(0x5000_2000));
    }

    #[test]
    fn strong_slot_resolution_rejects_an_out_of_range_handle() {
        let mut script = Script::new(3);
        let program = script.program().expect("it runs");
        assert_eq!(script.resolve(program, 0), None);
        assert_eq!(script.resolve(program, 0x8000_0070), None, "an empty slot");
        assert_eq!(
            script.resolve(program, 0x8fff_fff0),
            None,
            "beyond the slots"
        );
    }
}
