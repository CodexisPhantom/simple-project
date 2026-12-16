//! Hot-path cost of a disabled callsite and an enabled `info` event (observability.md §2.4,
//! P6 benches table).
//!
//! Run with `cargo bench -p sixm-common --bench log_hot_path`. It prints p50 and p99 per event
//! over fixed-size batches against the documented budgets and records criterion estimates for the
//! CI baseline comparison. A budget excess exits non-zero unless
//! `SIXM_BENCH_ALLOW_BUDGET_EXCESS=1` is set; the CI bench job sets it because hosted Windows and
//! Ubuntu runners have both observed over the 150 ns p50 budget. If `SIXM_LOG` is set in the
//! environment, the benchmark re-runs itself with that variable removed so the configured
//! filter decides what is enabled.
//!
//! The benchmark installs logging with the production file writer behind the ring (in a
//! temporary directory; console off so the benchmark does not flood stderr). Sink I/O runs on
//! the writer thread, not on the caller, so this is the production per-event cost on the hot
//! path: format one line and push it into the bounded non-blocking ring. The tight loop can
//! fill the 4096-line ring faster than the writer thread writes the temporary file, so the
//! reported `ring_dropped` count is expected; every event still formats the line and attempts
//! the bounded push on the caller thread.

use std::ffi::OsString;
use std::hint::black_box;
use std::time::Instant;

use criterion::Criterion;

const DISABLED_BATCH: usize = 1_000;
const ENABLED_BATCH: usize = 1_000;
const SAMPLES: usize = 200;
const TRIALS: usize = 5;

const DISABLED_BUDGET_NS: f64 = 5.0;
const ENABLED_P50_BUDGET_NS: f64 = 150.0;
const ENABLED_P99_BUDGET_NS: f64 = 250.0;
const ALLOW_BUDGET_EXCESS_ENV: &str = "SIXM_BENCH_ALLOW_BUDGET_EXCESS";

fn budget_excess_is_fatal() -> bool {
    std::env::var(ALLOW_BUDGET_EXCESS_ENV).map_or(true, |value| value != "1")
}

fn should_run_manual_measurement(args: impl IntoIterator<Item = OsString>) -> bool {
    let mut args = args.into_iter();
    let _program = args.next();
    let mut has_bench_flag = false;
    let mut expects_value = false;
    for arg in args {
        if expects_value {
            expects_value = false;
            continue;
        }
        let Some(arg) = arg.to_str() else {
            return false;
        };
        match arg {
            "--bench" => has_bench_flag = true,
            "--list" | "--help" | "-h" | "--version" | "-V" | "--test" | "--profile-time"
            | "--" => return false,
            "-c"
            | "--color"
            | "--colour"
            | "-s"
            | "--save-baseline"
            | "-b"
            | "--baseline"
            | "--format"
            | "--load-baseline"
            | "--sample-size"
            | "--warm-up-time"
            | "--measurement-time"
            | "--nresamples"
            | "--noise-threshold"
            | "--confidence-level"
            | "--significance-level"
            | "--plotting-backend"
            | "--output-format" => expects_value = true,
            flag if flag.starts_with('-') => {}
            _filter => return false,
        }
    }
    has_bench_flag && !expects_value
}

struct Stats {
    p50: f64,
    p99: f64,
}

fn one_trial(mut event: impl FnMut(usize), batch: usize) -> Stats {
    let mut samples = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let start = Instant::now();
        for index in 0..batch {
            event(index);
        }
        let elapsed_ns = start.elapsed().as_nanos() as f64;
        samples.push(elapsed_ns / batch as f64);
    }
    samples.sort_by(|a, b| a.total_cmp(b));
    let p50_index = samples.len() / 2;
    let p99_index = ((samples.len() as f64 * 0.99).ceil() as usize)
        .saturating_sub(1)
        .min(samples.len() - 1);
    Stats {
        p50: samples[p50_index],
        p99: samples[p99_index],
    }
}

/// Repeat the trial and take the median p50 and median p99, so one scheduler preemption on a
/// shared machine does not decide the benchmark.
fn measure(mut event: impl FnMut(usize), batch: usize) -> Stats {
    let mut p50s = Vec::with_capacity(TRIALS);
    let mut p99s = Vec::with_capacity(TRIALS);
    for _ in 0..TRIALS {
        let stats = one_trial(&mut event, batch);
        p50s.push(stats.p50);
        p99s.push(stats.p99);
    }
    p50s.sort_by(|a, b| a.total_cmp(b));
    p99s.sort_by(|a, b| a.total_cmp(b));
    Stats {
        p50: p50s[TRIALS / 2],
        p99: p99s[TRIALS / 2],
    }
}

fn main() {
    let args = std::env::args_os().collect::<Vec<_>>();
    if std::env::var_os("SIXM_LOG").is_some() {
        let exe = std::env::current_exe().expect("current bench executable");
        let status = std::process::Command::new(exe)
            .args(args.iter().skip(1))
            .env_remove("SIXM_LOG")
            .status()
            .expect("re-run bench without SIXM_LOG");
        std::process::exit(status.code().unwrap_or(1));
    }

    let dir = std::env::temp_dir().join(format!(
        "sixm-log-bench-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos())
    ));
    let settings = sixm_common::LogSettings {
        filter: Some("info,bench_disabled=off".to_owned()),
        dir: Some(dir.clone()),
        file: true,
        console: false,
        ..sixm_common::LogSettings::default()
    };
    let guard = sixm_common::logging::init(sixm_common::Role::Server, &settings)
        .expect("initialise benchmark logging");

    if should_run_manual_measurement(args.iter().cloned()) {
        // Warm up both callsites (first evaluation can register callsites and take a slow path).
        for _ in 0..1_000 {
            tracing::trace!(target: "bench_disabled", "disabled");
            tracing::info!(target: "bench_enabled", value = 1u64, "enabled");
        }

        let disabled = measure(
            |_| {
                tracing::trace!(target: "bench_disabled", "disabled");
            },
            DISABLED_BATCH,
        );
        let enabled = measure(
            |index| {
                tracing::info!(
                    target: "bench_enabled",
                    value = std::hint::black_box(index as u64),
                    "enabled"
                );
            },
            ENABLED_BATCH,
        );

        let dropped = guard.dropped_lines();

        println!(
            "disabled_callsite: p50={:.2} ns, p99={:.2} ns (budget: <= {DISABLED_BUDGET_NS} ns)",
            disabled.p50, disabled.p99
        );
        println!(
            "enabled_info: p50={:.2} ns, p99={:.2} ns (budget: p50 <= {ENABLED_P50_BUDGET_NS} ns, \
             p99 <= {ENABLED_P99_BUDGET_NS} ns), ring_dropped={dropped}",
            enabled.p50, enabled.p99
        );

        let disabled_ok = disabled.p50 <= DISABLED_BUDGET_NS && disabled.p99 <= DISABLED_BUDGET_NS;
        let enabled_ok =
            enabled.p50 <= ENABLED_P50_BUDGET_NS && enabled.p99 <= ENABLED_P99_BUDGET_NS;
        if !disabled_ok || !enabled_ok {
            eprintln!("log_hot_path budget exceeded");
            if budget_excess_is_fatal() {
                drop(guard);
                std::fs::remove_dir_all(&dir).ok();
                std::process::exit(1);
            }
            eprintln!("continuing without failing because {ALLOW_BUDGET_EXCESS_ENV}=1");
        }
    }

    let mut criterion = Criterion::default().configure_from_args();
    let mut group = criterion.benchmark_group("log_hot_path");
    group.bench_function("disabled_callsite", |b| {
        b.iter(|| {
            tracing::trace!(target: "bench_disabled", "disabled");
        });
    });
    group.bench_function("enabled_info", |b| {
        b.iter(|| {
            tracing::info!(
                target: "bench_enabled",
                value = black_box(1u64),
                "enabled"
            );
        });
    });
    group.finish();
    criterion.final_summary();

    drop(guard);
    std::fs::remove_dir_all(&dir).ok();
}
