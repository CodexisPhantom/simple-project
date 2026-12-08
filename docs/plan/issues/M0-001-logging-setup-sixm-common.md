# Logging setup in `sixm-common` (tracing, file + console, non-blocking writer)

- Milestone: M0 — Foundation
- Labels: owner/dev-b, area/sixm-common, type/feature
- Size: M
- Depends on: M0-007
- Budget: B1 (<= 1 ms per frame)

## Context

Every binary needs one logging setup, and no binary should build a subscriber itself
([observability.md](../observability.md#21-one-setup-in-sixm-common)). This issue builds the layers, the
filter and the non-blocking ring; rotation is a separate issue (M0-009).

The game thread must never block on I/O: `tracing_appender::non_blocking` over a bounded ring of 4096
lines, a writer thread behind it, and a counter when the ring is full
([observability.md](../observability.md#24-the-game-thread-never-blocks-d15), D15, D16). The filter is one
`EnvFilter` per process, resolved as `SIXM_LOG` then `[log] filter` then the role default, default
`info,sixm_net=warn,quinn=warn,rustls=warn,hyper=warn`
([observability.md](../observability.md#22-filter)). `Role` lives in `sixm-telemetry`
([ADR-0025](../decisions/0025-telemetry-crate.md)); logging itself stays in `sixm-common` (D16).

The client DLL initialises logging on its worker thread, never in `DllMain`, because `init` allocates,
opens files and spawns a thread ([observability.md](../observability.md#21-one-setup-in-sixm-common),
gotcha 1 in [third-party.md](../research/third-party.md)).

## Scope

- `Cargo.toml`: add `tracing`, `tracing-subscriber` (env-filter) and `tracing-appender` to
  `[workspace.dependencies]`, no heavy default features (convention 7).
- `crates/core/common/Cargo.toml`: depend on them as `{ workspace = true }` plus `sixm-telemetry`.
- `crates/core/common/src/lib.rs`: crate doc gains the file/console/ring contract under *Owns*; `mod`
  lines and `pub use` of the public surface.
- `crates/core/common/src/logging.rs`: `init(role, settings) -> LoggingGuard`, `LogSettings` with
  `Default` (the documented numbers of §2.3: 4096 queue lines, `max_file_mb` 64, `max_dir_mb` 200,
  `retention_days` 7).
- `crates/core/common/src/logging/filter.rs`: `SIXM_LOG` to `EnvFilter`, per-role default string.
- `crates/core/common/src/logging/layer.rs`: file layer, console layer, and the
  `OutputDebugStringW` layer for Windows developer builds; one global filter shared by every layer.
- `crates/core/common/src/logging/guard.rs`: `LoggingGuard` with `flush()` and `dropped_lines()`.
- `crates/core/common/src/logging/throttle.rs`: `Throttle`, at most one event per interval.
- `crates/core/common/src/paths.rs`: re-export of `sixm_telemetry::paths` for binary authors.
- `crates/core/common/benches/log_hot_path.rs`: `log_hot_path`, disabled callsite and enabled `info`
  event.
- `apps/server/src/main.rs`: call `logging::init(Role::Server, &settings)` and hold the guard for the
  process lifetime.

## Out of scope

- Daily rotation, the retention sweep and the size safety net (M0-009).
- The TOML loader and the environment variables that fill `LogSettings` (M0-002); this issue consumes
  the struct.
- Client and bot wiring (M1 spike 1, M3); the crash record (M0-010); the metrics line (M0-008).
- The per-layer filter experiment: one filter per process is decided (§2.2).

## Acceptance criteria

- `cargo test -p sixm-common` includes `logging::filter::tests::filter_precedence_env_beats_config_beats_default`
  (P6 row 3).
- `cargo test -p sixm-common --test logging_ring` runs `stalled_writer_drops_and_counts`: with
  `SIXM_LOG=trace`, 10 000 events from one thread and a stalled writer, the caller stays responsive
  and `LoggingGuard::dropped_lines()` is above zero (P6 row 3).
- `cargo test -p sixm-common` includes `logging::tests::unwritable_dir_falls_back_to_console`: `init`
  against a read-only directory returns `Ok`, reports no file and logs one warning with the OS error
  ([observability.md](../observability.md#p4-flows) flow 5).
- `cargo bench -p sixm-common --bench log_hot_path` reports a disabled callsite at 5 ns or less and an
  enabled `info` event at p50 <= 150 ns, p99 <= 250 ns (P6 benches table).
- `cargo run -p sixm-server` writes `logs/server/server-<pid>.<YYYY-MM-DD>.log` under
  `%LOCALAPPDATA%\SixM\` (Linux: `$XDG_STATE_HOME/sixm`), containing the startup lines, and prints the
  same lines on the console. Checked by hand in the run directory.
- `cargo clippy --workspace --all-targets -- -D warnings` and `cargo xtask layering` stay green.

## Notes / references

- Per-frame logging is forbidden; anything per-frame is a counter or histogram (§2.4). The
  `log_hot_path` bench is the guard.
- The log counters of [observability.md §5.2](../observability.md#52-client-counters-sampled-or-recorded-on-the-game-thread)
  (`sixm_client_log_lines_dropped_total`, `sixm_client_log_write_errors_total`,
  `sixm_client_log_cost_ns`) are exposed here as `LoggingGuard::dropped_lines()` and a write-error
  count; registering them in the metrics registry is M0-008.
- Nothing here may log session tokens, keys or payloads (D7, §2.5); the types that could are in
  `sixm-security` (M3) and must implement `Debug` as `<redacted>`.
- Inconsistency in the source doc: §2.4 prose gives logging "<= 4 events per frame, <= 1 µs per frame"
  while the budget table in the same section allows 5 µs for logging. The bench polices per-event
  cost; which per-frame number stands is an open question for the owner (see report).
- Existing state: `crates/core/common/src/lib.rs` is a doc comment and `#![forbid(unsafe_code)]`
  only, `Cargo.toml` declares no dependencies, and the workspace has no `benches/` directory yet.
