# `sixm-telemetry` skeleton: Role, paths, Clock

- Milestone: M0 — Foundation
- Labels: owner/dev-b, area/sixm-telemetry, type/feature
- Size: S
- Depends on: none
- Budget: none

## Context

`sixm-telemetry` is the one crate map change the plan asks for: a core crate below `sixm-common` that
owns the metrics registry, the crash record, the position log, the clock abstraction and the log paths
([ADR-0025](../decisions/0025-telemetry-crate.md),
[observability.md](../observability.md#implementation-plan)). `sixm-common` keeps logging and config
and depends on this crate; five binaries and `xtask` read the paths through it.

This issue is the skeleton that the rest of M0 builds on: `Role`, the path tree, and `Clock` with a
system and a virtual implementation. Nothing measures anything yet.

## Scope

- `crates/core/telemetry/Cargo.toml`: package `sixm-telemetry`, workspace version and lints, no
  dependencies yet. The workspace already has `members = ["crates/core/*"]`, so no `Cargo.toml` edit at
  the root is needed.
- `crates/core/telemetry/src/lib.rs`: `#![forbid(unsafe_code)]` and the four-heading crate doc (*Owns*,
  *Must not*, *Depends on*, *Entry points*), `mod` lines and `pub use`.
- `crates/core/telemetry/src/error.rs`: `Error` and `Result<T>` per the M0-003 template.
- `crates/core/telemetry/src/clock.rs`: `Clock` trait (`monotonic_us`, `unix_ms`), `SystemClock`,
  `VirtualClock` with `advance` and `set_offset`, `MonotonicUs`.
- `crates/core/telemetry/src/paths.rs`: `data_dir(role)`, `log_dir`, `dump_dir`, `status_dir`,
  `session_dir`, producing the tree of
  [observability.md §2.3](../observability.md#23-files-rotation-retention) from
  `%LOCALAPPDATA%` or `$XDG_STATE_HOME`, with `~/.local/state/sixm` as the Linux fallback.

## Out of scope

- The metrics registry and export (M0-008), the crash record and panic hook (M0-010), the position log
  (M3-M4).
- Anything Windows-specific: no `MiniDumpWriteDump`, no `OutputDebugStringW`, no `QueryPerformanceCounter`
  (D13, and P6 row 1 asserts the crate builds on Linux).
- Creating directories at construction time: paths are pure functions of the role and the environment.
- Crate-map edits in `docs/plan/architecture.md`, which this issue only proposes (see Notes).

## Acceptance criteria

- `cargo test -p sixm-telemetry` passes on Linux and on Windows, including a compile-time assertion
  that the crate uses no Windows API (P6 row 1).
- `cargo test -p sixm-telemetry` includes `paths::tests::linux_fallback_is_the_state_home`,
  `paths::tests::windows_root_is_localappdata` and `paths::tests::role_subdirectories` for the tree
  `logs/<role>`, `dumps`, `status`, `sessions`; each test sets one variable and runs alone.
- `cargo test -p sixm-telemetry` includes `clock::tests::virtual_clock_advances_monotonic_and_unix` and
  `clock::tests::set_offset_moves_unix_but_not_monotonic`.
- `cargo xtask layering` lists `sixm-telemetry` in the `core` layer and still passes.
- `cargo clippy --workspace --all-targets -- -D warnings` is green with the new crate.

## Notes / references

- Open question, owned by M1 spike 12: whether `%LOCALAPPDATA%` resolves inside the larp Proton prefix
  and whether the Linux launcher can read that path
  ([observability.md](../observability.md#p7-spike-dependencies), row 5; open question 6). The lookup
  must therefore stay in one function so a later change touches nothing else.
- `crates/core/common/src/paths.rs` re-exports this module for binary authors
  ([observability.md](../observability.md#p1-crates-and-modules)); that file is created by M0-001.
- Rust std has no directories API: read `LOCALAPPDATA`, then `XDG_STATE_HOME`, then `HOME`. Do not add
  the `directories` crate for three environment variables (KISS, and rule 7 on dependency weight).
- The dependency direction changes the crate map: `sixm-common` now depends on `sixm-telemetry`.
  [architecture.md](../architecture.md#dependency-graph) draws no telemetry node and
  [00-context.md §5.2](../../bootstrap/00-context.md#52-what-each-crate-owns) still says `common` sits
  at the bottom of everything. Both need an edit; ADR-0025 already decided the direction.
