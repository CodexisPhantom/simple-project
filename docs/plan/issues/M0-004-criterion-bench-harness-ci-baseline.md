# Criterion bench harness and CI baseline comparison

- Milestone: M0 — Foundation
- Labels: owner/dev-b, area/xtask, area/ci, type/chore
- Size: M
- Depends on: M0-001
- Budget: none

## Context

D15 makes every hot path a criterion benchmark and makes a budget regression fail review; the
measured rule is a stored baseline and a 10% regression failing the job, with the threshold tuned in
M3 ([performance.md](../performance.md#how-each-budget-is-measured), budget table in
[performance.md](../performance.md#budgets)). Nothing in the repository implements it: there is no
`criterion` dependency, no `benches/` directory in any crate, and `.github/workflows/ci.yml` runs only
fmt, clippy, build, test and the layering check. Every later milestone adds benches (P6 of
[observability.md](../observability.md#p6-tests-and-benches) lists four for the M0-M3 path alone), so
the gate has to exist before the benches do.

This issue builds the harness and the gate, not the individual benches: each bench belongs to the issue
whose code it measures.

## Scope

- `Cargo.toml`: add `criterion` to `[workspace.dependencies]`; no other bench framework.
- `.github/workflows/ci.yml`: a `bench` job that runs the workspace benches with
  `cargo bench --workspace`, keeps the previous run's results, and fails when any benchmark regresses
  by more than the threshold.
- `xtask/src/main.rs`: dispatch for the comparison command, documented in the `usage()` text next to
  `layering`.
- `xtask/src/layering.rs` is untouched; the command itself is a new module in `xtask/src/` (see Notes:
  the plan names no path for it).
- `.github/workflows/ci.yml`: cache the baseline so a pull request compares against the default
  branch's numbers, not against its own previous run.
- Bench file location convention (decided here, so later issues need not ask): every bench lives
  in the crate that owns the hot path, at `crates/**/benches/<bench>.rs`, registered in that
  crate's `Cargo.toml` as `[[bench]] name = "<bench>", harness = false`; the bench name is the
  file stem and is unique within the crate. No workspace-level `benches/` directory. The stored
  baseline is a committed JSON file per target triple at `benches/baseline/<target-triple>.json`,
  refreshed on the default branch (see Notes); the CI cache only speeds up criterion's raw data,
  it is not the baseline source of truth.

## Out of scope

- The benches of M0-001 (`log_hot_path`) and M0-008 (`metrics_record`): each lands in its own issue and
  is gated by this harness.
- Benchmarks of later milestones, the M9 step-up load test, hardware profiles for the published curve.
- A benchmark dashboard, historical graphs or a Grafana-style sink.
- Tuning the 10% threshold: that is M3, per [performance.md](../performance.md#how-each-budget-is-measured).

## Acceptance criteria

- `cargo bench -p sixm-common --bench log_hot_path` runs locally and writes the criterion estimates
  under `target/` that the comparison reads.
- `cargo xtask bench --help` prints the threshold flag and it defaults to 10 percent, visible in the
  command output.
- The gate fails on demand: run `cargo xtask bench --max-regression 0` against two runs and it exits
  non-zero naming the regressed benchmark; run it with the default and it exits 0. Both transcripts
  quoted in the pull request.
- The `bench` job appears in `.github/workflows/ci.yml`, is green on a pull request that adds no
  benchmark, and its job log shows the target triple and the threshold it applied.
- A single benchmark regression of 15% is caught: verified once by slowing one bench body on a
  throwaway branch and reading the red job.
- The convention holds on the first real bench: `crates/core/common/benches/log_hot_path.rs`
  exists with `[[bench]] harness = false`, and a later crate bench
  (for example `crates/core/resources/benches/manifest_parse.rs`, bench id `manifest/parse`,
  wanted by [M6-003](../issues/M6-003-resource-manifest-package-digest.md)) needs no new decision —
  only its own file in its own crate.
- `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` stay green with
  criterion in the workspace.

## Notes / references

- Resolved here: the baseline lives in a committed file,
  `benches/baseline/<target-triple>.json`, refreshed on the default branch (by
  `cargo xtask bench --update-baseline` in the merge flow), so a baseline change is a reviewable
  diff. The workflow cache carries criterion's raw output between runs only; it is never what a
  pull request compares against.
- Open question: the comparator. `cargo xtask bench` (a new `xtask/src/bench.rs`, which no module tree
  in the plan lists) or `critcmp` invoked from the workflow. The `xtask` route is preferred because
  the threshold and the exit codes stay in code we test; the plan's `xtask` description ("layering
  check, codegen, packaging, build diff") needs the new word either way.
- Per-OS baselines: P6 says benches run "on the Windows runner for the graph and on Linux for the
  numbers", so a single baseline cannot serve both. The gate compares within one runner image.
- Criterion's default significance level is 5%; the 10% gate is ours and must be applied to the
  point estimate, not to criterion's own verdict, or noise on a shared runner turns the job red.
- Related: [performance.md](../performance.md) budgets B1-B8 and [risks.md](../risks.md) (budgets are
  requirements, ADR-0015).
