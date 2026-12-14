//! Hot-path cost of a disabled callsite vs an enabled `info!` event.
//!
//! This bench measures the single fmt layer steady state (console layer off):
//! the production server formats through both the file and the console layer,
//! so the real per-event cost is higher. Numbers are environment-dependent
//! (`--quick` mode, loaded machine) and are read against the §2.4 budget,
//! not as absolute guarantees.

use criterion::{Criterion, criterion_group, criterion_main};
use std::io;

/// Initialise logging once per bench process; the leaked guard keeps the
/// background writer alive for every group.
fn ensure_init() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let settings = sixm_common::LogSettings {
            filter: Some("info,bench_disabled=off".to_owned()),
            console: false,
            queue_lines: 4096,
            ..sixm_common::LogSettings::default()
        };
        if let Ok(guard) =
            sixm_common::logging::init_with_writer(sixm_common::Role::Server, &settings, io::sink())
        {
            Box::leak(Box::new(guard));
        }
    });
}

fn disabled_callsite(c: &mut Criterion) {
    ensure_init();
    c.bench_function("disabled_callsite", |b| {
        b.iter(|| {
            tracing::trace!(target: "bench_disabled", "disabled");
        });
    });
}

fn enabled_info(c: &mut Criterion) {
    ensure_init();
    c.bench_function("enabled_info", |b| {
        b.iter(|| {
            tracing::info!(target: "bench_enabled", value = 1u64, "enabled");
        });
    });
}

criterion_group!(benches, disabled_callsite, enabled_info);
criterion_main!(benches);
