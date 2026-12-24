//! Criterion benchmark of where one event of the input goes while a page has the keyboard
//! (ui.md §7: at most 100 ns).
//!
//! Run with `cargo bench -p sixm-host --bench input_route`. Over its budget it exits non-zero unless
//! `SIXM_BENCH_ALLOW_BUDGET_EXCESS=1` is set, which the CI bench job does.

#[cfg(windows)]
fn main() {
    use std::hint::black_box;
    use std::time::Instant;

    use sixm_game_api::{InputEvent, Key};
    use sixm_host::input::{capture, producer, subscribe};

    const EVENTS: u32 = 100_000;
    const BUDGET_NS: u128 = 100;

    // The queue fills after its first events, so what is measured drops the oldest: the longer way.
    let _sink = subscribe().expect("no other sink");
    capture().expect("a sink is there");
    let events = producer().expect("no other producer");
    let route = || events.forward(black_box(InputEvent::KeyDown(Key(65))));

    let mut criterion = criterion::Criterion::default().configure_from_args();
    criterion.bench_function("input_route/decide", |bencher| bencher.iter(route));
    criterion.final_summary();

    let started = Instant::now();
    for _ in 0..EVENTS {
        black_box(route());
    }
    let each = started.elapsed().as_nanos() / u128::from(EVENTS);
    if each > BUDGET_NS && std::env::var_os("SIXM_BENCH_ALLOW_BUDGET_EXCESS").is_none() {
        eprintln!("input_route/decide: {each} ns an event, at most {BUDGET_NS}");
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {}
