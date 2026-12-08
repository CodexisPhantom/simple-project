# `cargo xtask exit-test`: CLI, table, JSON and exit codes

- Milestone: M4 — Sync v1 = MVP
- Labels: owner/dev-b, area/xtask, type/feature
- Size: S
- Depends on: M4-009
- Budget: none

## Context

The comparison maths is in `sixm_telemetry::position_log::compare` on purpose, so `sixm-bot` can assert the
same criteria in its own tests ([observability.md §6.4](../observability.md#64-the-tool)). What is missing
is the surface a person runs: `cargo xtask exit-test`, not a `sixm-bot` subcommand, because it is repo
tooling that must work over artefacts in CI with no game and no network.

This is observability work-order row 13, and it is the command [M4-012](M4-012-d1-exit-test-and-recorded-run.md)
quotes as the proof of the D1 exit test.

## Scope

- `xtask/src/exit_test.rs`: argument parsing (`--session`, `--report p99|histogram`, `--out`), the session
  directory walk, pairing owner and observer logs by session id and role from their headers, the markdown
  table, the JSON file default `<session>/exit-test.json`, and exit codes 0 and 1.
- `xtask/src/main.rs`: dispatch and the `usage()` text, next to `layering`, `codegen`, `build-diff`.
- `xtask/Cargo.toml`: a path dependency on `sixm-telemetry`, which is the only new dependency.
- The threshold source: `Thresholds` defaults from [ADR-0001](../decisions/0001-mvp-scope.md) (0.5 m foot,
  2 m vehicle, 60 join ticks, 60 grace ticks), overridable by flags for a re-measurement, never by a
  committed file.

## Out of scope

- The byte format, the writer, the reader and `compare`: M3-012, and the wiring plus the verdict logic:
  [M4-009](M4-009-position-log-wiring.md).
- Running the exit test and publishing the numbers:
  [M4-012](M4-012-d1-exit-test-and-recorded-run.md).
- Recording and replay: M3-014 and [M4-010](M4-010-bot-recording-and-replay.md).
- A CI job that runs a 30-minute session; the tool runs over stored artefacts only.

## Acceptance criteria

- `cargo xtask exit-test --session <dir>` prints the markdown table of
  [observability.md §6.3](../observability.md#63-comparison-and-the-d1-thresholds): per entity kind count,
  matched, gaps, mean, p50, p95, p99, max, and the 20 worst samples with their ticks, plus the join checks
  and the worst clock uncertainty.
- Exit codes: 1 on a single matched sample over the threshold in the strict mode; 0 with `--report p99`
  when only the tail exceeds; 1 when the worst clock uncertainty is above one tick; and a distinct message
  for each, in the wording of [§7.6](../observability.md#76-version-policy-and-failure-cases) where a
  version is involved.
- `--out` defaults to `<session>/exit-test.json`, and a test asserts the JSON's field set, because the file
  is read by the launcher's export ([observability.md §8](../observability.md#8-launcher-export)) and by
  [M4-012](M4-012-d1-exit-test-and-recorded-run.md).
- A session directory with a missing role, a bad magic or a short file fails with a message naming the file
  and the byte offset ([§6.4](../observability.md#64-the-tool) reader rules).
- `cargo test -p xtask exit_test_cli` covers the argument matrix and the exit codes against synthetic
  position-log pairs, and runs without a game and without a network.
- `cargo xtask exit-test --help` documents the thresholds it applies and where they come from.
- `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` stay green with
  `xtask`'s new dependency.

## Notes / references

- [ADR-0001](../decisions/0001-mvp-scope.md) (thresholds), [ADR-0025](../decisions/0025-telemetry-crate.md)
  (the format lives in the crate so this tool can read it).
- Split rationale: the frozen id M4-009 carries the wiring and the comparison, this issue carries the CLI.
  Merged, the pair is two M-sized work-order rows in one issue, which the sizing rule forbids.
- Open question, recorded: [observability.md](../observability.md) does not say whether the tool takes the
  two real clients' logs and the six bots' logs in one invocation (the table then mixes roles). This issue
  pairs strictly by (role, session id) and prints one table row per pairing, which is what
  [§6.3](../observability.md#63-comparison-and-the-d1-thresholds) implies.
