//! What it costs to keep track of a picture of a page (ui.md §6): a new one is opened, the older of
//! its page leaves, and what the GPU is done with is dropped.
//!
//! Run with `cargo bench -p sixm-ui --bench texture_cache`. An entry over the budget exits non-zero
//! unless `SIXM_BENCH_ALLOW_BUDGET_EXCESS=1` is set, which the CI bench job does.

use std::hint::black_box;
use std::time::{Duration, Instant};

use criterion::Criterion;
use sixm_ui::{PageId, TextureCache, TextureToken};

const BUDGET: Duration = Duration::from_micros(5);
const RUNS: u64 = 100_000;

fn main() {
    let mut cache = TextureCache::new(2..64);
    let mut next = 0_u64;
    let mut open_one = |cache: &mut TextureCache<u64>| {
        next += 1;
        let page = PageId::new((next % 4) as u32 + 1);
        let token = TextureToken::from_u64(next).expect("not zero");
        black_box(cache.slot(page, token, next, |_| Some(next)));
        cache.recycle(next.saturating_sub(2));
    };
    if std::env::args().any(|arg| arg == "--bench") {
        let started = Instant::now();
        for _ in 0..RUNS {
            open_one(&mut cache);
        }
        let took = started.elapsed() / RUNS as u32;
        println!("texture_cache/open_recycle: {took:?} (budget: <= {BUDGET:?})");
        let is_lenient = std::env::var("SIXM_BENCH_ALLOW_BUDGET_EXCESS").is_ok_and(|it| it == "1");
        if took > BUDGET && !is_lenient {
            eprintln!("texture_cache/open_recycle is over its budget");
            std::process::exit(1);
        }
    }
    let mut criterion = Criterion::default().configure_from_args();
    criterion.bench_function("texture_cache/open_recycle", |bencher| {
        bencher.iter(|| open_one(&mut cache));
    });
    criterion.final_summary();
}
