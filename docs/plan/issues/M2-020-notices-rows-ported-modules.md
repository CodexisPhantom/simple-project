# Notices rows for every ported module

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/notices, type/docs
- Size: S
- Depends on: M2-003, M2-006, M2-007, M2-009, M2-012
- Budget: none

## Context

D4 makes SixM GPL-3.0-or-later and allows reuse from every `third_party` project, on one condition:
each reused piece gets a row in `THIRD_PARTY_NOTICES.md` with source, path, license and commit
([ADR-0003](../decisions/0003-rust-only.md), [ADR-0004](../decisions/0004-license.md)).
[game-adapter.md §18](../game-adapter.md#18-ported-logic-and-notices) lists the seven modules that are
ported from ViceHook (MIT) and says the row is added by the issue that lands the module, not before.

M2 is where all of them land at once, so one issue produces the rows rather than nine PRs touching the
same file. Kerosene contributes no code: its lessons are architectural and cited in the ADRs.

## Scope

- `THIRD_PARTY_NOTICES.md`: one row per module of the
  [§18](../game-adapter.md#18-ported-logic-and-notices) table — `sixm-host::image` +
  `sixm-gta6::identity`, `sixm-gta6::scan`, `sixm-gta6::invoker` + `cell`, `sixm-host::tick`,
  `sixm-gta6::program` + `spawn`, `sixm-host::input`, and the native name/id data (GTA VI NativeDB via
  `sdk/inc/natives.h`, CC BY 4.0) — each with upstream path, the `third_party/vicehook` line ranges the
  port derives from, license and submodule commit.
- `docs/plan/game-adapter.md` §18: no change expected; if a row turned out wrong during the port, the
  table is corrected here.

## Out of scope

- Files whose modules live in other milestones: CEF (M7), mlua (M6), quinn (an unmodified dependency).
- Relicensing anything, or a `LICENSES/` directory restructure.
- The layering and dependency checks: `cargo xtask layering` already exists.

## Acceptance criteria

- `THIRD_PARTY_NOTICES.md` contains one row for each of the seven module groups in
  [§18](../game-adapter.md#18-ported-logic-and-notices), and a reviewer comparing the two tables finds
  no module in code that lacks a row: the seven `sixm-host`/`sixm-gta6` module names appear in both.
- Every row names a license, a `third_party/` path and a commit hash taken from
  `git submodule status`, so the row can be checked against the tree.
- `grep -c 'vicehook' THIRD_PARTY_NOTICES.md` equals the number of ported module groups, so an
  accidental duplicate row or a missing one is visible.
- The file is valid Markdown and the existing table renders (checked in the PR preview); no other row
  of the file changes.

## Notes / references

- The rule "added by the issue that lands the module" is why this is one issue in M2 and not one per
  module: all seven land inside the same milestone and the same file, so seven PRs would conflict.
- Native ids and names come from NativeDB through the ViceHook header, which is CC BY 4.0, not MIT:
  the row's license cell says so, and the data file's `source` fields already point at
  `sdk/inc/natives.h`.
- Decision refs: D4, [ADR-0003](../decisions/0003-rust-only.md), [ADR-0004](../decisions/0004-license.md),
  R5.
