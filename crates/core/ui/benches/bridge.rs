//! What a message over the bridge costs before anybody reads it (ui.md §6).
//!
//! Run with `cargo bench -p sixm-ui --bench bridge`. A message of 1 KiB over the budget exits
//! non-zero unless `SIXM_BENCH_ALLOW_BUDGET_EXCESS=1` is set, which the CI bench job does. It also
//! prints what the largest message costs, and what reading it into a value would.

use std::hint::black_box;
use std::time::{Duration, Instant};

use criterion::Criterion;
use sixm_telemetry::MonotonicUs;
use sixm_ui::{Bridge, Envelope, PageDescriptor, PageId, UiConfig};

const BUDGET: Duration = Duration::from_micros(2);
const RUNS: u32 = 10_001;

/// Fields as a script of a HUD sends them, about this many bytes.
fn message(bytes: usize) -> String {
    let mut text = "{\"first\":true".to_owned();
    for index in 0.. {
        let field = format!(",\"field{index}\":\"some text\",\"at{index}\":[1.5,-20,300]");
        if text.len() + field.len() >= bytes {
            break;
        }
        text.push_str(&field);
    }
    text + "}"
}

/// The median time of one call.
fn median(mut run: impl FnMut(MonotonicUs)) -> Duration {
    // A second later each time, so that no limit is reached.
    let time = |second: u32| {
        let now = MonotonicUs(i64::from(second) * 1_000_000);
        let started = Instant::now();
        run(now);
        started.elapsed()
    };
    let mut times: Vec<_> = (1..=RUNS).map(time).collect();
    times.sort_unstable();
    times[times.len() / 2]
}

fn main() {
    let mut bridge = Bridge::new(&UiConfig::default());
    let page = PageDescriptor::new("hud", "index.html", Vec::new(), Vec::new(), false);
    bridge.open(PageId::new(1), &page.expect("valid"), MonotonicUs(0));
    let small = message(1 << 10);
    let mut send = |text: &str, now| {
        let envelope = Envelope::from_script("hud", text.as_bytes());
        black_box(bridge.send(&envelope, now)).expect("it passes");
    };
    if std::env::args().any(|arg| arg == "--bench") {
        let took = median(|now| send(&small, now));
        println!("bridge/envelope_validate: {took:?} for 1 KiB (budget: <= {BUDGET:?})");
        let large = message(64 << 10);
        let all = median(|now| send(&large, now));
        let parsed = median(|_| {
            let value = serde_json::from_str::<serde_json::Value>(&large);
            black_box(value.expect("JSON"));
        });
        println!("bridge/largest: {all:?} for 64 KiB, and {parsed:?} to parse it");
        let is_lenient = std::env::var("SIXM_BENCH_ALLOW_BUDGET_EXCESS").is_ok_and(|it| it == "1");
        if took > BUDGET && !is_lenient {
            eprintln!("bridge/envelope_validate is over its budget");
            std::process::exit(1);
        }
    }
    let mut criterion = Criterion::default().configure_from_args();
    let mut second = i64::from(RUNS) * 4;
    criterion.bench_function("bridge/envelope_validate", |b| {
        b.iter(|| {
            second += 1;
            send(&small, MonotonicUs(second * 1_000_000));
        });
    });
    criterion.final_summary();
}
