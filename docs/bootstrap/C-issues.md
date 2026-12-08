# SixM — Session C: issue files for M0–M10

> Paste this into a fresh agent session at the repository root, after session B is merged.
> No code is written in this session.

## 0. Role and inputs

You are the lead architect of SixM. Read these before writing anything:
`docs/bootstrap/00-context.md`, `docs/plan/milestones.md`, `docs/plan/architecture.md`,
`docs/plan/performance.md`, `docs/plan/risks.md`, `docs/plan/research/third-party.md`.
Read the other `docs/plan/*.md` files and ADRs when an issue depends on them.

Work on a branch `bootstrap/issues` from `dev`. Do not push. Do not create GitHub issues.

## 1. Scope

Write issue files for **every milestone M0–M10**, cut from the "Work order" of each
`## Implementation plan` and from `milestones.md`. You may split, merge or add issues; update
`milestones.md` to match. Later milestones (D14) get no issues.

- **M0–M4 issues are final.**
- **M5–M10 issues are provisional**: add the label `status/provisional`, and in `Notes`, list the
  M1 spikes whose results can change them.
- Add a last M1 issue, **"Re-plan after spikes"**: read every spike result, update the affected
  docs and ADRs, and rewrite or delete provisional issues; its acceptance criterion is that no
  provisional issue contradicts a spike result.

You may use one subagent per milestone. Each subagent's brief contains the milestone section,
the template below, the paths to read, and the size rule. Check every result yourself before
writing it to the repo.

## 2. Issue files

Path: `docs/plan/issues/M<n>-<nnn>-<slug>.md`. Use this template exactly:

```markdown
# <title>

- Milestone: M<n> — <name>
- Labels: <area/...>, <type: feature|spike|chore|docs|test>, <platform if any>
- Size: S (≤1 day) | M (2–3 days)   (split anything larger)
- Depends on: <issue ids or "none">
- Budget: <the D15 budget this issue touches, or "none">

## Context
Why this exists, with links to docs/plan files, ADRs and third_party paths.

## Scope
What to do, as a short checklist.

## Out of scope
What this issue does not do.

## Acceptance criteria
Testable statements. Each one names the test, benchmark, command or in-game check that proves it.

## Notes / references
```

Rules:
- Spike issues end with a written result (a section in the relevant `docs/plan/*.md`, plus an ADR
  if a decision follows), not with production code. Their acceptance criteria name that document
  section.
- Any issue that touches a hot path names its benchmark and budget.
- Every issue's `Scope` names the crate and module paths it creates or changes (for example
  `crates/core/sync/src/snapshot.rs`), taken from the module trees in the implementation plans.
- The M4 exit issue is the D1 exit test exactly as written in `00-context.md`.
- Spread the issues across both developers so that at least two independent chains can run at once
  (for example: the game adapter chain and the network chain).

## 3. Index and checks

1. Write `docs/plan/issues/INDEX.md`: a table (id, title, milestone, size, depends on) and a Mermaid
   dependency graph.
2. Check with a throwaway script in the scratchpad (not in the repo):
   - every `Depends on` id exists;
   - there are no cycles;
   - no M2+ issue starts before the M1 spike it depends on;
   - there is no size above M.

   Fix the issues until every check passes.

## 4. Finish

1. Commit (issues, index, milestones update). Do not push.
2. Print: the issue count per milestone, the critical path through M4 and through M10 (ids, total days), the two
   parallel chains for the two developers, the check script's output, and the open questions that
   remain.
