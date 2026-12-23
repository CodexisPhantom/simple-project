//! Criterion benchmarks of what the client does in the game most often: calling a native
//! (game-adapter.md §9) and walking the pointers of the script program (§13).
//!
//! Run with `cargo bench -p sixm-gta6 --bench invoker_call`. The game is made up, but its natives are
//! called and its memory is read as in the real one. Only the question to Windows is missing, which
//! is asked once per region and tick.

use std::hint::black_box;
use std::mem;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use sixm_game_api::EntityHandle;
use sixm_gta6::invoker::NativeContext;
use sixm_gta6::raw::{Process, Region};
use sixm_gta6::{Bindings, BuildData, Invoker, Memory, Natives, Program};

const RAW: &str = include_str!("../../../../data/builds/1794606036-7e4cf638cd8febe3.toml");
const PED: EntityHandle = EntityHandle { a: 1, b: 2 };
const TYPES: usize = 4096;
const HANDLE: u32 = 0x8000_0010;

/// This process as the game.
struct Here {
    slots: usize,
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

    unsafe fn call(&self, _: usize, context: usize, _: usize) -> usize {
        // SAFETY: the context of the made-up game has its program behind the vtable.
        unsafe { *(context as *const usize).add(1) }
    }

    fn thread(&self) -> u32 {
        1
    }

    unsafe fn call_native(&self, handler: usize, context: &mut NativeContext) {
        // SAFETY: every native of the made-up game is `coords`.
        let handler: extern "system" fn(*mut NativeContext) = unsafe { mem::transmute(handler) };
        handler(context);
    }
}

extern "system" fn coords(context: *mut NativeContext) {
    // SAFETY: the invoker calls this with three arguments and room for 32 return cells.
    unsafe {
        let context = &mut *context;
        *context.ret = black_box(*context.args);
        *context.ret.add(1) = black_box(*context.args.add(1));
    }
}

fn single_call(criterion: &mut Criterion) {
    let mut data = BuildData::parse(RAW).expect("the committed file");
    data.scan.min_bound_natives = 0;
    let mut bindings = Bindings::new();
    for native in data.natives.values() {
        bindings.bind(native.id, coords as *const ());
    }
    let natives = Natives::resolve(&data, &bindings).expect("all bound");
    let mut invoker = Invoker::new(Here { slots: 0 }, natives, &data.invoker);
    // SAFETY: there is no game, and this is the only thread.
    unsafe { invoker.enter() };
    criterion.bench_function("single_call", |bencher| {
        bencher.iter(|| invoker.coords(black_box(PED)).expect("it runs"));
    });
    // `coords` answers with the first two arguments, so whoever is asked for sits nowhere: all four
    // seats are tried.
    let state = |invoker: &mut Invoker<Here>| {
        let ped = invoker.player_ped()?;
        invoker.player_state(ped.unwrap_or(PED))
    };
    criterion.bench_function("player_state_11_calls", |bencher| {
        bencher.iter(|| black_box(state(&mut invoker)).expect("it runs"));
    });
    // The most calls a frame has time for if the game takes 15 µs for each.
    criterion.bench_function("batch_32_calls", |bencher| {
        bencher.iter(|| {
            for _ in 0..32 {
                black_box(invoker.coords(black_box(PED)).expect("it runs"));
            }
        });
    });
}

/// Memory of the made-up game, in which every object has a place.
struct Heap(Vec<u64>);

impl Heap {
    fn at(&self, offset: usize) -> usize {
        self.0.as_ptr() as usize + offset
    }

    fn put<const N: usize>(&mut self, offset: usize, bytes: [u8; N]) {
        assert!(offset + N <= self.0.len() * 8);
        // SAFETY: inside of the allocation.
        unsafe {
            std::ptr::write_unaligned((self.0.as_mut_ptr() as usize + offset) as *mut _, bytes)
        };
    }

    fn put_u64(&mut self, offset: usize, value: usize) {
        self.put(offset, (value as u64).to_le_bytes());
    }
}

/// A script program with one range of [`TYPES`] types, and one strong handle.
fn program_resolve_strong(criterion: &mut Criterion) {
    const VTABLE: usize = 0x1000;
    const BLOCK: usize = 0x2000;
    const CONTEXT: usize = 0x4000;
    const PROGRAM: usize = 0x5000;
    const STRONG: usize = 0x6000;
    const SLOTS: usize = 0x8000;
    const TABLE: usize = 0x9000;
    const MODULE: usize = 0xa000;
    const RECORDS: usize = 0xb000;

    let layout = BuildData::parse(RAW).expect("the committed file").program;
    let last = RECORDS + (TYPES - 1) * layout.type_record_size;
    let mut heap = Heap(vec![0; (last + layout.type_record_size) / 8]);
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
        (SLOTS + 24, PROGRAM),
    ] {
        let to = heap.at(to);
        heap.put_u64(at, to);
    }
    let getter = heap.at(VTABLE);
    heap.put_u64(VTABLE + layout.getter_offset, getter);
    heap.put(PROGRAM + layout.type_count_offset, 1_u32.to_le_bytes());
    heap.put(TABLE + 20, (TYPES as u32).to_le_bytes());
    heap.put(STRONG + layout.strong_stride_offset, 24_u32.to_le_bytes());
    heap.put_u64(last + layout.type_hash_offset, 7);

    let image = heap.at(0)..heap.at(BLOCK);
    let process = Here { slots: heap.at(0) };
    let mut memory = Memory::new(image);
    let mut slot = None;
    let mut group = criterion.benchmark_group("program_resolve_strong");
    group.bench_function("poll", |bencher| {
        bencher.iter(|| {
            memory.next_tick();
            let program = Program::current(&process, &mut memory, &layout, &mut slot)?;
            let object = program.resolve_strong(&process, &mut memory, &layout, black_box(HANDLE));
            assert!(object.is_some());
            sixm_gta6::Result::Ok(object)
        });
    });
    group.bench_function("token_of_4096", |bencher| {
        bencher.iter(|| {
            memory.next_tick();
            let program = Program::current(&process, &mut memory, &layout, &mut slot)?;
            let token = program.task_token(&process, &mut memory, &layout, black_box(7))?;
            assert_eq!(token, Some(TYPES as u32 - 1));
            sixm_gta6::Result::Ok(token)
        });
    });
    group.finish();
}

criterion_group! {
    name = benches;
    config = Criterion::default().measurement_time(Duration::from_secs(2));
    targets = single_call, program_resolve_strong
}
criterion_main!(benches);
