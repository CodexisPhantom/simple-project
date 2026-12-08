# Publish the scaling curve

- Milestone: M9 — Scale
- Labels: owner/dev-b, area/docs, area/performance, type/docs, status/provisional
- Size: S
- Depends on: M9-003, M9-004, M9-007, M9-008, M9-009
- Budget: B5 (<= 16.6 ms CPU per tick), B6 (bandwidth per client), B8 (0 allocations per tick)

## Context

This is the milestone-closing issue: its acceptance criterion is the M9 exit criterion of
[../milestones.md](../milestones.md), and D6 of `docs/bootstrap/00-context.md` is the promise it keeps —
"the most players per server process that the hardware allows, measured and published".

M9-003 produces the step-up run, M9-004 the profiling report, M9-007 to M9-009 the three fixes. What is
missing is the publication: a document next to
[../fivem-baseline.md](../fivem-baseline.md) that a stranger can read to find out how many players one
process of this server holds, on which machine, with which scenario, and what broke first. It also has to
settle the "tune in M9" markers that this milestone exists to remove from
[../performance.md](../performance.md), [../networking.md](../networking.md),
[../observability.md](../observability.md) and [../scripting.md](../scripting.md), and answer
[../fivem-baseline.md#open-questions](../fivem-baseline.md#open-questions): whether FiveM is measured on
the same hardware or only cited.

## Scope

- A new document `docs/plan/scaling.md` (name is a proposal, see Notes) next to
  [../fivem-baseline.md](../fivem-baseline.md), containing: the hardware profile, the scenario (recordings
  used, players on foot and in vehicles, one routing bucket, the standard 5-resource set), the step-up
  schedule, and one row per step with players, tick p50/p99/max, CPU per player per tick, bandwidth mean and
  p99 per client, and server RSS.
- The max-players result, defined as the last step under all budgets for 30 consecutive seconds, plus what
  broke at the next step (B5, B6 or RAM) since that names the next bottleneck.
- The curves as tables, and a mermaid chart if it renders: players against tick time, bandwidth and RAM.
- The post-fix numbers, with the pre-fix run kept as a clearly labelled baseline so the fixes of M9-007 to
  M9-009 are visible in the same document.
- The FiveM comparison: the rows of [../fivem-baseline.md](../fivem-baseline.md) that M9 filled in with a
  measurement, and an explicit statement of which rows stay "to measure" and why.
- Remove or replace the "initial, tune in M9" markers that M9 settles in
  [../performance.md#budgets](../performance.md#budgets),
  [../networking.md#10-bandwidth-per-client](../networking.md#10-bandwidth-per-client),
  [../networking.md#8-interest-management-r4](../networking.md#8-interest-management-r4) and
  [../observability.md#53-server-counters](../observability.md#53-server-counters); list the markers that
  M9 did not settle, each with the milestone that now owns it.
- One line in [../milestones.md](../milestones.md) M9 section pointing at the publication.

## Out of scope

- New measurements of its own: every number comes from a run artifact referenced from the document, or from
  [../fivem-baseline.md](../fivem-baseline.md).
- Fixing or tuning anything the curve exposes; a bottleneck found after M9 closes is a new issue.
- Marketing copy or a comparison of features. This document is numbers.
- Rewriting [../performance.md](../performance.md)'s method; if the method was wrong, that is a contradiction
  reported to the owner, not an edit inside this issue.

## Acceptance criteria

- **The M9 exit criterion, verbatim:** the step-up curve of
  [../performance.md#m9-method-max-players-per-process](../performance.md#m9-method-max-players-per-process)
  is published next to [../fivem-baseline.md](../fivem-baseline.md), and the top three costs are profiled and
  fixed once — proven by the published curve carrying post-fix numbers, and by M9-007, M9-008 and M9-009
  each linking their before-and-after step in it.
- Every published number is traceable: each table row names the run directory or artifact it came from, and
  re-reading that `summary.json` reproduces the row.
- The hardware profile and the scenario are stated once, in a section a reader can copy onto their own
  machine; the run flags of M9-003 are quoted, not paraphrased.
- `grep -rn "tune in M9" docs/plan` returns only the markers the document itself lists as unsettled, each
  naming its new owner's milestone. The command and its output are in the pull request.
- [../fivem-baseline.md#open-questions](../fivem-baseline.md#open-questions) is answered for the FiveM
  question, either with the measured table or with the stated reason no like-for-like run was possible (no
  licence tier for the slot count, no bot client, no controlled scene).
- M9-010 can read the quinn share of the tick and of the bandwidth out of the published tables without
  re-reading raw artifacts.
- `cargo fmt --all --check` and the docs link check, if the repository has one, stay green; internal links in
  the new document resolve.

## Notes / references

- Spikes that can change this issue: M1-005 (per-build entity limits set N, and the publication must state
  the N it ran with; if N changes after the curve is published, the curve is re-run rather than re-worded).
- Open question, for the owner: the file name. [../performance.md](../performance.md) says "publish the curve
  next to [../fivem-baseline.md](../fivem-baseline.md)" without naming a document. `docs/plan/scaling.md` is
  proposed because the pair reads as baseline and result; `docs/plan/performance-results.md` is the
  alternative if the owner wants performance.md to stay the single entry point.
- Open question: where the raw artifacts live. [../observability.md](../observability.md) puts runs in a
  session directory; the launcher's export (M5) is for player machines. A published curve with no artifact
  is an assertion, so the owner decides between committing a small `summary.json` per run under `docs/` and
  attaching them to the pull request.
- Ordering: this issue can only close after M9-007 to M9-009, which is why it depends on them. Writing the
  document's skeleton early (scenario and hardware sections) is allowed and keeps the run reproducible.
- Related: ADR-0015, D6, [../risks.md](../risks.md) R4 (entity limits shape the curve).
