# Config loading in `sixm-common` (TOML, documented defaults, env override)

- Milestone: M0 — Foundation
- Labels: owner/dev-b, area/sixm-common, type/feature
- Size: M
- Depends on: M0-007
- Budget: none

## Context

Config is TOML (D16), and a binary reads it in one place: `config.rs` is `sixm-common`'s
([observability.md](../observability.md#p3-data)). The M0 exit criterion asks that `sixm-server` uses
both logging and config. The file is shared: the launcher, the client and the UI read
`%LOCALAPPDATA%\SixM\config.toml` with per-section ownership, and each writer preserves the other
sections and unknown keys ([launcher.md](../launcher.md), open question 13; install layout in
[ui.md](../ui.md)). The path comes from `sixm_telemetry::paths` (M0-007).

Precedence is environment, then file, then the documented default, as with the log filter
([observability.md](../observability.md#22-filter)); the variables are `SIXM_LOG`, `SIXM_LOG_DIR`,
`SIXM_LOG_CONSOLE`, `SIXM_METRICS_INTERVAL_MS` ([observability.md](../observability.md#p3-data)).

## Scope

- `Cargo.toml`: add `serde` (derive) and `toml` to `[workspace.dependencies]`.
- `crates/core/common/Cargo.toml`: depend on them plus `sixm-telemetry`.
- `crates/core/common/src/config.rs`: `Config` with a `log` section deserialised into
  `LogSettings`, `schema` version key, `load(path)`, `default_path(role)`, and the environment
  override applied after the file and before use.
- `crates/core/common/src/lib.rs`: export `Config`, `LogSettings` glue and the error type.
- `crates/core/common/src/logging.rs`: `init` takes the resolved `LogSettings` (shared with M0-001).
- `apps/server/src/main.rs`: `--config <path>` argument, default path for `Role::Server`, load, then
  `logging::init`.

## Out of scope

- The `[metrics]` and `[record]` sections: they are parsed by the issues that own them (M0-008, M3).
- Writing or rewriting the file: the launcher owns the rewrite that preserves foreign keys (M5).
- A config watcher or reload; per-layer and per-build config data.
- Convars and `server.cfg` (M6).

## Acceptance criteria

- `cargo test -p sixm-common` includes `config::tests::defaults_match_the_documented_numbers`: the
  defaults equal §2.3's values (4096 queue lines, 64 MB per file, 200 MB per directory, 7 days).
- `cargo test -p sixm-common` includes `config::tests::env_beats_file_beats_default` for `SIXM_LOG_DIR`
  and `SIXM_LOG_CONSOLE`; each case is one test so the environment mutation stays single-threaded.
- `cargo test -p sixm-common` includes `config::tests::unknown_sections_do_not_fail`: a fixture with
  `[ui]`, `[launcher]` and `[layer]` sections loads and `[log]` values are read, so the shared file
  survives a client-side load.
- `cargo run -p sixm-server -- --config /nonexistent.toml` starts, logs one line naming the missing
  path and the role default, and runs with defaults (manual check, exit code 0).
- `cargo run -p sixm-server -- --config <file with a syntax error>` exits non-zero with the path, line
  and column, with no log file written (manual check).
- `cargo test -p sixm-common` includes `config::tests::default_path_is_the_role_data_dir`: the path is
  `paths::data_dir(role)/config.toml`.
- `cargo xtask layering` stays green with `sixm-common` depending on `sixm-telemetry` (ADR-0025).

## Notes / references

- Split of ownership with M0-001: M0-001 defines `LogSettings` and its `Default`; this issue only reads
  a file and the environment into that struct. Neither issue edits the other's test.
- Open question: whether an unknown `schema` value must refuse the file or warn. The plan shows
  `schema = 1` ([launcher.md](../launcher.md)) and never states the policy; this issue warns and
  continues until the owner says otherwise.
- Open question: whether `sixm-common` or each binary owns `--config`; this issue assumes the binary,
  because apps parse arguments (convention 6) and the crate must stay free of `clap`.
- `docs/plan/observability.md` §P1's module tree for `sixm-common` lists `paths.rs` but not
  `config.rs`, although §P3 calls `config.rs` `sixm-common`'s. The tree should gain the file.
- Existing state: no TOML config file exists in the repository and `apps/server/src/main.rs` is an
  empty `main`.
