# UI counters and the D15 regression gate

- Milestone: M7 — UI v1
- Labels: owner/dev-a, area/sixm-host, area/observability, type/feature, platform/windows, status/provisional
- Size: M
- Depends on: M0-004, M0-008, M7-003, M7-005, M7-013
- Budget: B4 (<= 250 MB for CEF processes), B2 (<= 0.05 ms per present)

## Context

Work order rows 17 and 18 of [ui.md](../ui.md#5-work-order), merged because they are one day each and
share the same registry and the same CI wiring. Two separate requirements meet here. First, the UI's cost
must be visible in a normal session, not only in a bench: [ui.md](../ui.md#8-lifecycle-process-model-and-install-layout)
requires the client to report every CEF process's working set "so the budget is observable in a normal
session". Second, [ADR-0015](../decisions/0015-performance-budgets.md) makes a budget regression fail
review, and the harness that compares benchmarks exists from M0-004 while the graders live in
[observability.md](../observability.md#52-client-counters-sampled-or-recorded-on-the-game-thread).

## Scope

- New counters in `crates/adapters/host/src/present/composite.rs`, `present/texture.rs` and
  `crates/adapters/ui-cef/src/handler/render.rs`: paints per page per second, composite command-list
  records per present, dropped CPU paints, texture cache opens and evictions per second.
- CEF process working sets: browser, GPU, renderer per page and utility, summed, read through a job object
  or a process-tree walk, off-thread, every 5 s, matching the sampling rule of the existing client
  counters.
- Registry rows in [observability.md](../observability.md#52-client-counters-sampled-or-recorded-on-the-game-thread)
  for each new counter, with unit, owner crate and budget column filled.
- The existing `sixm_client_present_cost_us` histogram covers the composite: this issue asserts the timer
  wraps our draw and nothing else, so B2 and the detour overhead stay distinguishable.
- The D15 gate: the two UI benches run in the Windows CI job against the stored baseline with M0-004's
  comparator, and the review checklist gains one line for the in-game B2 and B4 check.

## Out of scope

- New metric infrastructure: the registry and export are M0-008.
- The bench harness and its threshold: M0-004.
- A dashboard, graphs or a historical store.
- Server-side counters.

## Acceptance criteria

- Every new counter appears in the in-game dev console or overlay over a 60 s run with one page visible,
  and the values match a hand-computed count for a known sequence (a test drives the mock backend and
  compares).
- CEF working-set sampling: a unit test over a fake process list asserts the total is the sum of the four
  process kinds and that the walk costs less than the 5 s sampling period; in game, at 1 and 4 pages, the
  total is at or below 250 MB (B4), recorded with build id, layer and config in the M7 exit report.
- `cargo bench -p sixm-ui --bench bridge` and `cargo bench -p sixm-ui --bench composite_frame` run in the
  Windows CI job, compare against the stored baseline, and fail the job above 10 percent.
- A deliberate 20 percent slowdown of one bench body turns the job red once, and the log names the bench;
  the red run is quoted in the pull request.
- `sixm_client_present_cost_us` measures our draw only: a test asserts no other phase records into it, and
  the in-game histogram with UI hidden stays within noise of the no-UI baseline.
- The review checklist item exists in the repository (`.github/` pull request template or the review
  checklist M0-005 created) and names B2 and B4 with their thresholds.

## Notes / references

- Spikes that can change this issue: M1-007 (the real B2 cost, and whether the counter belongs to the
  composite or to the whole present call), M1-008 (the real B4 split per process, which decides whether the
  page cap drops), M1-012 (Proton's working-set accounting differs from Windows', and the Linux client
  reports what it can).
- Open question: [observability.md](../observability.md#52-client-counters-sampled-or-recorded-on-the-game-thread)
  has no CEF-specific rows today, so this issue adds them. Names follow the existing `sixm_client_`
  convention; the final spelling is decided once, in the registry, not in the code comments.
- Contradiction found: [performance.md](../performance.md#how-each-budget-is-measured) measures B4 with "M7
  UI test with 5 UI pages" while [ui.md](../ui.md#2-ui-pages-origins-and-file-serving) caps `max_pages` at
  4. Either the B4 test raises the cap for the measurement or performance.md is corrected to 4.
- Open question: the working-set walk needs a job object or `NtQueryInformationProcess`; whichever is
  chosen, the sampling must stay off the game thread, as `sixm_client_ram_private_mb` already does.
