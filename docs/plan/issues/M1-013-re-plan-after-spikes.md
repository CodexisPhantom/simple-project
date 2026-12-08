# Re-plan after spikes

- Milestone: M1 — Research spikes
- Labels: owner/dev-a, owner/dev-b, area/docs, type/docs
- Size: M
- Depends on: M1-001, M1-002, M1-003, M1-004, M1-005, M1-006, M1-007, M1-008, M1-009, M1-010, M1-011, M1-012
- Budget: none

## Context

Every spike ends with a written result, and the plan is only as good as the last time it was read against
one. This issue is the read-back: it folds twelve results into the documents and ADRs, and it settles
every provisional issue that a result contradicts. Session C wrote M5-M10 as `status/provisional` for
exactly this reason ([C-issues.md §1](../../bootstrap/C-issues.md)); the M1 exit criterion is that no
provisional issue contradicts a spike result ([milestones.md § M1](../milestones.md#m1--research-spikes)).
It also carries the game-adapter work order's row 22, "spike findings folded back into this document and
the ADRs", for the game adapter specifically.

One owner may do the document half alone, which is why both owner labels are on the issue; the review of
the provisional issues should be done by the developer who did not write them.

## Scope

- Read all twelve results in place: [game-adapter.md §3-§15](../game-adapter.md),
  [ui.md §3, §4, §8, §9](../ui.md), [observability.md §2.3-§4](../observability.md),
  [networking.md §2.3](../networking.md#23-the-dlls-own-network-q1),
  [scripting.md §4.2-§4.4](../scripting.md#4-the-lua-host),
  [launcher.md §3, §4, §12](../launcher.md), [security.md §7, §11](../security.md),
  [risks.md](../risks.md).
- Update the affected sections so no place still says "to measure" for a number a spike measured, and no
  place still calls *initial* a value the spike replaced.
- [performance.md](../performance.md#budgets): fill B2 from spike 7, B4 from spike 8, B7 from spike 3, the
  scripting share of B1 from spike 10, and the scan and invoker figures the plan tracks next to them.
- Confirm or amend the ADRs: [0019](../decisions/0019-present-hook.md),
  [0020](../decisions/0020-fault-policy.md), [0021](../decisions/0021-tick-without-fibers.md),
  [0022](../decisions/0022-build-identity.md), [0023](../decisions/0023-detours.md). A new ADR only if a
  spike forces a design change the existing ones cannot absorb (the launcher relay if spike 6 failed, a
  crash-writer process if spike 1 failed, a per-resource browser if spike 8 failed).
- Rewrite or delete every provisional issue under `docs/plan/issues/` (M5-M10, label
  `status/provisional`) that a result contradicts, and record which spike each was checked against.
- Regenerate `docs/plan/issues/INDEX.md` and update the M5-M10 issue lists in
  [milestones.md](../milestones.md) to match the files that exist, including any issue that moved
  milestone, grew a dependency on an M1 result, or was deleted.
- Delete the throwaway spike code, or say per file what stays and under which feature.

## Out of scope

- Any spike's measurement itself: if a result is missing, the fix is to run that spike, not to plan around
  it here.
- Adding later-milestone issues that no spike result requires.
- Changing a locked decision D1-D18: a contradiction with one is an open question for the owner
  ([00-context.md §0](../../bootstrap/00-context.md)), not an edit.

## Acceptance criteria

- `grep -rn "tune in M1" docs/plan/` returns nothing: every value the spikes were meant to set carries a
  measured number, or an explicit "not measured, because <reason>".
- `grep -rn "pending M1" docs/plan/decisions/` returns nothing: each of ADR-0019 to ADR-0023 has a Status
  line stating its outcome, and an amended ADR names the spike and the section that changed it.
- Every one of the twelve results appears in the document its issue named, as a "Spike N result"
  subsection with at least one number, or with the missing-measurement reason.
- The review of the provisional issues is recorded in [milestones.md](../milestones.md#m1--research-spikes)
  as one line per provisional file: `kept`, `rewritten` or `deleted`, plus the spike ids that drove the
  decision. A scratch script asserts that the ids in `docs/plan/issues/INDEX.md` equal the file names
  present, so the index cannot drift.
- No provisional issue contradicts a result: for each "if the result is X, change Y" row in the eight
  spike-dependency tables, either Y changed, or the row now records the measured value that made the
  "if" false. The check is a read of every `status/provisional` file against each of the twelve results,
  performed by the developer who did not write that file, and the table rows are listed in the review
  line that covers them.
- The workspace still passes `cargo xtask layering` and `cargo xtask codegen --check` after the spike
  code is removed, and no crate under `crates/`, `apps/` or `xtask/` contains a `spike` feature
  reference that no longer compiles.
- [risks.md](../risks.md) shows R1, R2, R3, R6, R7, R10, R11, R12 as closed or explicitly carried, each
  with the spike that decided it.

## Notes / references

- The M1 exit criterion is not "the spikes ran", it is "every spike has a written result answering the
  questions it owns, and ADR-0019 to ADR-0023 are confirmed or amended"
  ([milestones.md § M1](../milestones.md#m1--research-spikes)). Hold the acceptance criteria to that
  sentence.
- Threshold for a forced ADR: only a change that alters a decision's *choice*, not a change to a number
  inside it. B2, B4 and B7 are numbers, so they belong in performance.md; "the innermost present hook does
  not work with the XeSS-FG proxy" is a choice, so it belongs in ADR-0019's Consequences and in the host
  profile.
- Two provisional-issue patterns to expect: a milestone whose start date is now wrong because a spike
  changed a prerequisite (M7 after spike 8, M10 after spike 12), and an issue whose scope halves because
  a spike settled a design question (M7-003 after spike 8, M5-002 after spike 11).
- Keep the rewritten provisional issues' ids. Renumbering breaks the links from the subsystem documents
  and from this milestone's `Depends on` lines; a deleted issue's id stays absent, not reused.
