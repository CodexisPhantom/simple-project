//! A synthetic PE image and a process that is no game, shared by the unit tests; never compiled into
//! the crate.

use std::cell::Cell as Counter;
use std::collections::BTreeMap;

use crate::build_data::BuildData;
use crate::cell::{Cell, MAX_CELLS};
use crate::image::Image;
use crate::invoker::{Invoker, NativeContext};
use crate::natives::Natives;
use crate::raw::{Process, Region};
use crate::scan::Bindings;

/// The committed build data.
pub(crate) use crate::build_data::EMBEDDED_BUILD_RAW as RAW;

const E_LFANEW: usize = 0x80;
const OPTIONAL_HEADER_LEN: usize = 0xf0;
const SECTION_TABLE_OFFSET: usize = E_LFANEW + 4 + 20 + OPTIONAL_HEADER_LEN;
const DEBUG_DIRECTORY_RVA: usize = 0x5800;
const CODEVIEW_RVA: usize = 0x5900;
const EXCEPTION_DIRECTORY_RVA: usize = 0x6000;
const TEXT_VA: u32 = 0x1000;
const TEXT_SIZE: u32 = 0x4000;
const RDATA_VA: u32 = 0x5000;
const RDATA_SIZE: u32 = 0x3000;

/// A synthetic 64-bit PE image laid out in mapped address order.
pub(crate) struct TestPe {
    /// The mapped image bytes, indexed by RVA.
    pub bytes: Vec<u8>,
    /// RVA of the `.text` section.
    pub text_va: u32,
    /// Place inside the buffer where the section table starts.
    pub section_table_offset: usize,
    timestamp: u32,
}

impl TestPe {
    /// Build a valid two-section image (`.text` and `.rdata`) with a CodeView record.
    pub fn new(size: usize) -> Self {
        let len = size.max(0x8000);
        let mut bytes = vec![0u8; len];
        bytes[0..2].copy_from_slice(&0x5a4du16.to_le_bytes());
        bytes[0x3c..0x40].copy_from_slice(&(E_LFANEW as u32).to_le_bytes());
        bytes[E_LFANEW..E_LFANEW + 4].copy_from_slice(b"PE\0\0");
        let file_header = E_LFANEW + 4;
        bytes[file_header..file_header + 2].copy_from_slice(&0x8664u16.to_le_bytes());
        bytes[file_header + 2..file_header + 4].copy_from_slice(&2u16.to_le_bytes());
        bytes[file_header + 16..file_header + 18]
            .copy_from_slice(&(OPTIONAL_HEADER_LEN as u16).to_le_bytes());
        let optional = file_header + 20;
        bytes[optional..optional + 2].copy_from_slice(&0x20bu16.to_le_bytes());
        bytes[optional + 56..optional + 60].copy_from_slice(&(len as u32).to_le_bytes());
        bytes[optional + 60..optional + 64].copy_from_slice(&0x400u32.to_le_bytes());
        bytes[optional + 108..optional + 112].copy_from_slice(&16u32.to_le_bytes());

        let mut pe = Self {
            bytes,
            text_va: TEXT_VA,
            section_table_offset: SECTION_TABLE_OFFSET,
            timestamp: 0,
        };
        pe.write_section(0, ".text", TEXT_VA, TEXT_SIZE);
        pe.write_section(1, ".rdata", RDATA_VA, RDATA_SIZE);
        pe.set_debug_directory(DEBUG_DIRECTORY_RVA, 28);
        pe.set_code_view([0u8; 16], 0, "game_scarlett_master.pdb");
        pe
    }

    /// Write a section header; the count of them stays as it is.
    pub fn write_section(&mut self, index: usize, name: &str, va: u32, size: u32) {
        let offset = SECTION_TABLE_OFFSET + index * 40;
        let name_bytes = name.as_bytes();
        self.bytes[offset..offset + name_bytes.len()].copy_from_slice(name_bytes);
        self.bytes[offset + 8..offset + 12].copy_from_slice(&size.to_le_bytes());
        self.bytes[offset + 12..offset + 16].copy_from_slice(&va.to_le_bytes());
    }

    fn set_optional_u32(&mut self, optional_offset: usize, value: u32) {
        self.bytes[optional_offset..optional_offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// Set the `FileHeader.TimeDateStamp`.
    pub fn set_timestamp(&mut self, timestamp: u32) {
        self.timestamp = timestamp;
        let offset = E_LFANEW + 4 + 4;
        self.bytes[offset..offset + 4].copy_from_slice(&timestamp.to_le_bytes());
    }

    /// Set the debug directory location and size.
    pub fn set_debug_directory(&mut self, rva: usize, size: u32) {
        let optional = E_LFANEW + 4 + 20;
        let dir = optional + 112 + 6 * 8;
        self.set_optional_u32(dir, rva as u32);
        self.set_optional_u32(dir + 4, size);
    }

    /// Set the exception directory location and size.
    pub fn set_exception_directory(&mut self, rva: usize, size: u32) {
        let optional = E_LFANEW + 4 + 20;
        let dir = optional + 112 + 3 * 8;
        self.set_optional_u32(dir, rva as u32);
        self.set_optional_u32(dir + 4, size);
    }

    /// Write one debug directory entry and its CodeView `RSDS` record.
    pub fn set_code_view(&mut self, guid: [u8; 16], age: u32, pdb_name: &str) {
        let entry = DEBUG_DIRECTORY_RVA;
        self.bytes[entry + 12..entry + 16].copy_from_slice(&2u32.to_le_bytes());
        let pdb = pdb_name.as_bytes();
        let data_size = 24 + pdb.len() + 1;
        self.bytes[entry + 16..entry + 20].copy_from_slice(&(data_size as u32).to_le_bytes());
        self.bytes[entry + 20..entry + 24].copy_from_slice(&(CODEVIEW_RVA as u32).to_le_bytes());

        let record = CODEVIEW_RVA;
        self.bytes[record..record + 4].copy_from_slice(b"RSDS");
        self.bytes[record + 4..record + 20].copy_from_slice(&guid);
        self.bytes[record + 20..record + 24].copy_from_slice(&age.to_le_bytes());
        self.bytes[record + 24..record + 24 + pdb.len()].copy_from_slice(pdb);
        self.bytes[record + 24 + pdb.len()] = 0;
    }

    /// Parse the synthetic bytes as an [`Image`].
    pub fn image(&self) -> Image {
        // SAFETY: the `TestPe` owns the bytes and outlives the returned `Image` in every test.
        unsafe { Image::from_mapped(self.bytes.as_ptr(), self.bytes.len()) }
            .expect("synthetic image parses")
    }
}

/// Write a `RUNTIME_FUNCTION` entry into the synthetic exception directory.
pub(crate) fn write_runtime_function(pe: &mut TestPe, index: usize, begin: u32, end: u32) {
    let offset = EXCEPTION_DIRECTORY_RVA + index * 12;
    pe.bytes[offset..offset + 4].copy_from_slice(&begin.to_le_bytes());
    pe.bytes[offset + 4..offset + 8].copy_from_slice(&end.to_le_bytes());
    pe.bytes[offset + 8..offset + 12].copy_from_slice(&0u32.to_le_bytes());
}

/// RVA of the synthetic exception directory.
pub(crate) const fn exception_dir_rva() -> usize {
    EXCEPTION_DIRECTORY_RVA
}

/// What a native of a test does with its context, its arguments and its return cells.
pub(crate) type FakeNative = Box<dyn Fn(&NativeContext, &mut [Cell], &mut [Cell]) + Send>;

/// What a function of the game does with two pointers.
pub(crate) type FakeHelper = Box<dyn Fn(usize, usize) -> usize + Send>;

/// A process with the memory a test gives it.
#[derive(Default)]
pub(crate) struct FakeProcess {
    regions: BTreeMap<usize, (Vec<u8>, bool)>,
    /// Address of the thread local storage slots.
    pub slots: usize,
    /// What [`Process::call`] returns for each function.
    pub functions: BTreeMap<usize, usize>,
    /// Functions that do more than that.
    pub helpers: BTreeMap<usize, FakeHelper>,
    /// The natives, by the address of their code.
    pub natives: BTreeMap<usize, FakeNative>,
    /// Number of the running thread.
    pub thread: u32,
    queries: Counter<u32>,
    calls: Counter<u32>,
    native_calls: Counter<u32>,
}

impl FakeProcess {
    /// Memory with `bytes` at `at`.
    pub fn map(&mut self, at: usize, bytes: Vec<u8>) {
        self.regions.insert(at, (bytes, true));
    }

    /// The region that starts at `at` cannot be read any more.
    pub fn protect(&mut self, at: usize) {
        self.regions.get_mut(&at).expect("a region").1 = false;
    }

    /// How often a region was asked for.
    pub fn queries(&self) -> u32 {
        self.queries.get()
    }

    /// How often a function of the game was called.
    pub fn calls(&self) -> u32 {
        self.calls.get()
    }

    /// How often a native was called.
    pub fn native_calls(&self) -> u32 {
        self.native_calls.get()
    }

    /// Writes `bytes` into a region.
    pub fn write(&mut self, at: usize, bytes: &[u8]) {
        let (start, (region, _)) = self.regions.range_mut(..=at).next_back().expect("mapped");
        region[at - start..][..bytes.len()].copy_from_slice(bytes);
    }

    /// Writes a pointer or another 64-bit number.
    pub fn write_u64(&mut self, at: usize, value: usize) {
        self.write(at, &(value as u64).to_le_bytes());
    }

    /// Writes a 32-bit number.
    pub fn write_u32(&mut self, at: usize, value: u32) {
        self.write(at, &value.to_le_bytes());
    }
}

impl Process for FakeProcess {
    fn region(&self, at: usize) -> Option<Region> {
        self.queries.set(self.queries.get() + 1);
        let (start, (bytes, is_readable)) = self.regions.range(..=at).next_back()?;
        let region = Region {
            start: *start,
            end: start + bytes.len(),
            is_readable: *is_readable,
        };
        (at < region.end).then_some(region)
    }

    unsafe fn copy(&self, at: usize, into: &mut [u8]) {
        for (offset, byte) in into.iter_mut().enumerate() {
            let at = at + offset;
            let (start, (bytes, _)) = self.regions.range(..=at).next_back().expect("mapped");
            *byte = bytes[at - start];
        }
    }

    fn thread_slots(&self) -> usize {
        self.slots
    }

    unsafe fn call(&self, function: usize, first: usize, second: usize) -> usize {
        self.calls.set(self.calls.get() + 1);
        if let Some(helper) = self.helpers.get(&function) {
            return helper(first, second);
        }
        self.functions[&function]
    }

    fn thread(&self) -> u32 {
        self.thread
    }

    unsafe fn call_native(&self, handler: usize, context: &mut NativeContext) {
        // SAFETY: the invoker gives as many arguments as it says, and room for all return cells.
        let (args, ret) = unsafe {
            (
                std::slice::from_raw_parts_mut(context.args, context.argc as usize),
                std::slice::from_raw_parts_mut(context.ret, MAX_CELLS),
            )
        };
        self.native_calls.set(self.native_calls.get() + 1);
        self.natives[&handler](context, args, ret);
    }
}

/// Address of the code of a native in every [`game`].
pub(crate) fn native_address(name: &str) -> usize {
    let data = BuildData::parse(RAW).expect("the committed file");
    let index = data.natives.keys().position(|it| it == name);
    0x1_4000_0000 + index.expect("in the file") * 16
}

/// A native of a test that only looks at its arguments and its return cells.
pub(crate) type PlainNative = fn(&mut [Cell], &mut [Cell]);

/// A game in the middle of a tick, on thread 1, with these natives and the required ones.
pub(crate) fn game(natives: &[(&str, PlainNative)]) -> Invoker<FakeProcess> {
    game_in(FakeProcess::default(), natives)
}

/// The same in a process that has memory already.
pub(crate) fn game_in(
    mut process: FakeProcess,
    natives: &[(&str, PlainNative)],
) -> Invoker<FakeProcess> {
    let mut data = BuildData::parse(RAW).expect("the committed file");
    data.scan.min_bound_natives = 0;
    process.thread = 1;
    for (name, native) in natives {
        let native = *native;
        let native: FakeNative = Box::new(move |_, args, ret| native(args, ret));
        process.natives.insert(native_address(name), native);
    }
    let mut bindings = Bindings::new();
    let required = [
        &data.tick.carrier,
        &data.tick.frame_gate,
        &data.tick.thread_probe,
        &data.spawn.ped.native,
        &data.spawn.vehicle.native,
    ];
    for (name, native) in &data.natives {
        if required.contains(&name) || natives.iter().any(|(it, _)| it == name) {
            bindings.bind(native.id, native_address(name) as *const ());
        }
    }
    let natives = Natives::resolve(&data, &bindings).expect("all that is required");
    let mut invoker = Invoker::new(process, natives, &data.invoker);
    // SAFETY: the natives are the ones of the test.
    unsafe { invoker.enter() };
    invoker
}

/// A script program as the committed build data describes it.
pub(crate) mod script {
    use super::{FakeProcess, RAW};
    use crate::build_data::{BuildData, ProgramData};
    use crate::error::Result;
    use crate::memory::Memory;
    use crate::program::Program;

    pub const IMAGE: usize = 0x1_4000_0000;
    pub const HEAP: usize = 0x2_0000_0000;
    const BLOCK: usize = HEAP + 0x1000;
    pub const CONTEXT: usize = HEAP + 0x3000;
    const PROGRAM: usize = HEAP + 0x4000;
    const STRONG: usize = HEAP + 0x5000;
    const STRONG_SLOTS: usize = HEAP + 0x7000;
    const STRIDE: u32 = 24;
    /// The type ranges.
    pub const TYPES: usize = HEAP + 0x8000;
    const MODULES: usize = HEAP + 0x9000;
    const RECORDS: usize = 0x3_0000_0000;
    const TYPES_PER_RANGE: usize = 100;
    const GETTER: usize = IMAGE + 0x800;
    pub const FIRST_TOKENS: [u32; 2] = [0x100, 0x400];

    /// Hash of a type of a range.
    pub fn hash(range: usize, index: usize) -> u64 {
        0x50c4_0000_0000_0000 + (range * 1000 + index) as u64
    }

    pub fn layout() -> ProgramData {
        BuildData::parse(RAW).expect("the committed file").program
    }

    /// The memory of the game around one script.
    pub struct Script {
        pub process: FakeProcess,
        pub memory: Memory,
        pub layout: ProgramData,
        /// The slot that answered last.
        pub slot: Option<usize>,
        pins: u32,
    }

    impl Script {
        /// A game whose thread local storage is in `slot`.
        pub fn new(slot: usize) -> Self {
            let layout = layout();
            let mut process = FakeProcess::default();
            process.map(IMAGE, vec![0; 0x1000]);
            process.map(HEAP, vec![0; 0x1_0000]);
            process.slots = HEAP;
            process.write_u64(HEAP + slot * 8, BLOCK);
            process.write_u64(BLOCK + layout.context_offset, CONTEXT);
            process.write_u64(CONTEXT, IMAGE + 0x100);
            process.write_u64(IMAGE + 0x100 + layout.getter_offset, GETTER);
            process.functions.insert(GETTER, PROGRAM);
            process.write_u32(PROGRAM + layout.type_count_offset, 2);
            process.write_u64(PROGRAM + layout.type_table_offset, TYPES);
            process.write_u64(BLOCK + layout.strong_table_offset, STRONG);
            process.write_u64(STRONG + layout.strong_slots_offset, STRONG_SLOTS);
            process.write_u32(STRONG + layout.strong_stride_offset, STRIDE);
            for (range, first) in FIRST_TOKENS.into_iter().enumerate() {
                let (entry, module) = (
                    TYPES + range * layout.type_entry_size,
                    MODULES + range * 256,
                );
                let records = RECORDS + range * 0x10_0000;
                process.map(records, vec![0; TYPES_PER_RANGE * layout.type_record_size]);
                process.write_u64(entry, module);
                process.write_u32(entry + 16, first);
                process.write_u32(entry + 20, first + TYPES_PER_RANGE as u32);
                process.write_u64(module + layout.type_module_records, records);
                for index in 0..TYPES_PER_RANGE {
                    let record = records + index * layout.type_record_size;
                    let hash = hash(range, index) as usize;
                    process.write_u64(record + layout.type_hash_offset, hash);
                }
            }
            Self {
                process,
                memory: Memory::new(IMAGE..IMAGE + 0x1000),
                layout,
                slot: None,
                pins: 0,
            }
        }

        pub fn program(&mut self) -> Result<Program> {
            Program::current(
                &self.process,
                &mut self.memory,
                &self.layout,
                &mut self.slot,
            )
        }

        pub fn token(&mut self, program: Program, hash: u64) -> Result<Option<u32>> {
            program.task_token(&self.process, &mut self.memory, &self.layout, hash)
        }

        pub fn resolve(&mut self, program: Program, handle: u32) -> Option<usize> {
            program.resolve_strong(&self.process, &mut self.memory, &self.layout, handle)
        }

        /// A strong handle to `object`.
        pub fn pin(&mut self, object: usize) -> u32 {
            self.pins += 1;
            let handle = 0x8000_0000 | self.pins << 4;
            self.move_object(handle, object);
            handle
        }

        pub fn move_object(&mut self, handle: u32, object: usize) {
            let slot = (handle >> 4 & 0xff_ffff) as usize * STRIDE as usize;
            self.process
                .write_u64(STRONG_SLOTS + slot, object | 1 << 56);
        }
    }
}
