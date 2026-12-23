//! Criterion benchmarks of what the client does in the game most often: calling a native
//! (game-adapter.md §9) and walking the pointers of the script program (§13).
//!
//! Run with `cargo bench -p sixm-gta6 --bench invoker_call`. The game is made up, but its natives are
//! called and its memory is read as in the real one. Only the question to Windows is missing, which
//! is asked once per region and tick.

#[expect(dead_code, reason = "some is for the other benchmark")]
mod made_up;

use std::hint::black_box;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use made_up::{HANDLE, Heap, Here, TYPE, TYPES};
use sixm_game_api::EntityHandle;
use sixm_gta6::{Invoker, Memory, Program};

const PED: EntityHandle = EntityHandle { a: 1, b: 2 };

fn single_call(criterion: &mut Criterion) {
    let mut invoker = made_up::invoker(&made_up::data(), Here::default());
    criterion.bench_function("single_call", |bencher| {
        bencher.iter(|| invoker.coords(black_box(PED)).expect("it runs"));
    });
    // Every native answers with the first two arguments, so whoever is asked for sits nowhere: all four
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

fn program_resolve_strong(criterion: &mut Criterion) {
    let layout = made_up::data().program;
    let heap = Heap::with_program(&layout);
    let process = Here {
        slots: heap.at(0),
        ..Here::default()
    };
    let mut memory = Memory::new(heap.image());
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
            let token = program.task_token(&process, &mut memory, &layout, black_box(TYPE))?;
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
