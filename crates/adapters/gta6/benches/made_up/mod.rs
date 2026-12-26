//! The game of the benchmarks: natives that are called and memory that is read as in the real one.

use std::hint::black_box;
use std::mem;
use std::ops::Range;

use sixm_gta6::build_data::ProgramData;
use sixm_gta6::invoker::NativeContext;
use sixm_gta6::raw::{Process, Region};
use sixm_gta6::{Bindings, BuildData, Invoker, Natives};

const RAW: &str = concat!(
    include_str!("../../../../../data/builds/1794606036-7e4cf638cd8febe3.toml"),
    include_str!("../../../../../data/builds/1794606036-7e4cf638cd8febe3.models.toml"),
);
/// How many types the script program has.
pub const TYPES: usize = 4096;
/// The one strong handle there is.
pub const HANDLE: u32 = 0x8000_0010;
/// Hash of the last type.
pub const TYPE: u64 = 7;

/// The committed build data, for a game with as many natives as the client needs.
pub fn data() -> BuildData {
    let mut data = BuildData::parse(RAW).expect("the committed file");
    data.scan.min_bound_natives = 0;
    data
}

/// A game whose natives all answer with their first two arguments.
pub fn invoker(data: &BuildData, process: Here) -> Invoker<Here> {
    let mut bindings = Bindings::new();
    for native in data.natives.values() {
        bindings.bind(native.id, echo as *const ());
    }
    let natives = Natives::resolve(data, &bindings).expect("all bound");
    let mut invoker = Invoker::new(process, natives, &data.invoker);
    // SAFETY: there is no game, and this is the only thread.
    unsafe { invoker.enter() };
    invoker
}

/// This process as the game.
#[derive(Clone, Copy, Default)]
pub struct Here {
    /// Address of the slots of the thread local storage.
    pub slots: usize,
    /// Address of the helper that takes the strong handle [`HANDLE`].
    pub pin: usize,
}

impl Process for Here {
    fn region(&self, at: usize) -> Option<Region> {
        let start = at & !0xffff;
        Some(Region {
            start,
            end: start + 0x1_0000,
            is_readable: true,
        })
    }

    unsafe fn copy(&self, at: usize, into: &mut [u8]) {
        // SAFETY: the benchmark only reads what it allocated.
        unsafe { std::ptr::copy_nonoverlapping(at as *const u8, into.as_mut_ptr(), into.len()) };
    }

    fn thread_slots(&self) -> usize {
        self.slots
    }

    unsafe fn call(&self, function: usize, context: usize, _: usize) -> usize {
        if function == self.pin {
            // SAFETY: the holder of whoever pins, with room for four numbers.
            unsafe { *(context as *mut u64) = u64::from(HANDLE) };
            return 0;
        }
        // SAFETY: the context of the made-up game has its program behind the vtable.
        unsafe { *(context as *const usize).add(1) }
    }

    fn thread(&self) -> u32 {
        1
    }

    unsafe fn call_native(&self, handler: usize, context: &mut NativeContext) {
        // SAFETY: every native of the made-up game is `echo`.
        let handler: extern "system" fn(*mut NativeContext) = unsafe { mem::transmute(handler) };
        handler(context);
    }
}

extern "system" fn echo(context: *mut NativeContext) {
    // SAFETY: the invoker calls this with room for 32 arguments and for 32 return cells.
    unsafe {
        let context = &mut *context;
        *context.ret = black_box(*context.args);
        *context.ret.add(1) = black_box(*context.args.add(1));
    }
}

/// Memory of the made-up game, in which every object has a place.
pub struct Heap(Vec<u64>);

impl Heap {
    pub fn at(&self, offset: usize) -> usize {
        self.0.as_ptr() as usize + offset
    }

    pub fn put<const N: usize>(&mut self, offset: usize, bytes: [u8; N]) {
        assert!(offset + N <= self.0.len() * 8);
        // SAFETY: inside of the allocation.
        unsafe {
            std::ptr::write_unaligned((self.0.as_mut_ptr() as usize + offset) as *mut _, bytes)
        };
    }

    pub fn put_u64(&mut self, offset: usize, value: usize) {
        self.put(offset, (value as u64).to_le_bytes());
    }
}

const VTABLE: usize = 0x1000;
const BLOCK: usize = 0x2000;
const CONTEXT: usize = 0x4000;
const PROGRAM: usize = 0x5000;
const STRONG: usize = 0x6000;
const SLOTS: usize = 0x8000;
const TABLE: usize = 0x9000;
const MODULE: usize = 0xa000;
const RECORDS: usize = 0xb000;

/// Where the strong handle points. There is room for a task.
pub const OBJECT: usize = 0x7000;

impl Heap {
    /// A script program with one range of [`TYPES`] types, and one strong handle.
    pub fn with_program(layout: &ProgramData) -> Self {
        let last = RECORDS + (TYPES - 1) * layout.type_record_size;
        let mut heap = Self(vec![0; (last + layout.type_record_size) / 8]);
        for (at, to) in [
            (16 * 8, BLOCK),
            (BLOCK + layout.context_offset, CONTEXT),
            (CONTEXT, VTABLE),
            (CONTEXT + 8, PROGRAM),
            (PROGRAM + layout.type_table_offset, TABLE),
            (TABLE, MODULE),
            (MODULE + layout.type_module_records, RECORDS),
            (BLOCK + layout.strong_table_offset, STRONG),
            (STRONG + layout.strong_slots_offset, SLOTS),
            (SLOTS + 24, OBJECT),
        ] {
            let to = heap.at(to);
            heap.put_u64(at, to);
        }
        let getter = heap.at(VTABLE);
        heap.put_u64(VTABLE + layout.getter_offset, getter);
        heap.put(PROGRAM + layout.type_count_offset, 1_u32.to_le_bytes());
        heap.put(TABLE + 20, (TYPES as u32).to_le_bytes());
        heap.put(STRONG + layout.strong_stride_offset, 24_u32.to_le_bytes());
        heap.put_u64(last + layout.type_hash_offset, TYPE as usize);
        heap
    }

    /// The addresses that count as the image of the game.
    pub fn image(&self) -> Range<usize> {
        self.at(0)..self.at(BLOCK)
    }
}
