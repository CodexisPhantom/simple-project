# Issue templates (feature, bug, spike) and ADR template

- Milestone: M0 — Foundation
- Labels: owner/dev-a, area/docs, type/docs
- Size: S
- Depends on: none
- Budget: none

## Context

`CONTRIBUTING.md` tells contributors to open an issue "using the template in
`.github/ISSUE_TEMPLATE/` (to be added)" and lists what it must ask for: context, acceptance criteria,
and the risks and locked decisions the change touches. The directory does not exist. The M0 exit
criterion requires both issue and ADR templates in the repository
([milestones.md](../milestones.md#m0--foundation)).

The accepted decisions of [decisions/](../decisions/) share one shape (Status, Context, Decision,
Consequences, Alternatives rejected), for example [ADR-0025](../decisions/0025-telemetry-crate.md),
but a new ADR has no skeleton to copy from other than an existing file.

## Scope

- `.github/ISSUE_TEMPLATE/feature.md`: applicable labels, the milestone field, context, scope,
  acceptance criteria naming their proof, risk and decision refs (R1-R12, D1-D18 from
  [00-context.md](../../bootstrap/00-context.md)).
- `.github/ISSUE_TEMPLATE/bug.md`: what happened, what was expected, how to reproduce, the role and
  build (`sixm-telemetry`'s role and the client status file path), and the log line set to attach
  (`SIXM_LOG=debug`).
- `.github/ISSUE_TEMPLATE/spike.md`: the question, the time box, the throwaway artefact allowed, and
  a mandatory result field naming the `docs/plan/*.md` section that receives the answer plus the ADR
  it amends.
- `docs/plan/decisions/TEMPLATE.md`: the five headings of the accepted ADRs, with one line saying
  where numbering comes from, so a new ADR takes the next free number.
- `CONTRIBUTING.md`: replace "(to be added)" with the path, and add the ADR sentence pointing at the
  template.

## Out of scope

- The issue files under `docs/plan/issues/` and the format in
  [C-issues.md](../../bootstrap/C-issues.md): session C writes those.
- A pull request template, CODEOWNERS, label automation, milestone automation.
- Moving or renumbering the existing ADRs, or changing their heading names.

## Acceptance criteria

- GitHub renders three templates in the new-issue chooser on a branch of the repository; the chooser
  is shown in a screenshot attached to the pull request (or the `config.yml`-free default listing is
  quoted from the settings page).
- Each template's prompts cover the three headings `CONTRIBUTING.md` already promises: Context,
  Acceptance criteria, Risk and decision refs.
- `docs/plan/decisions/TEMPLATE.md` carries the same five `##` headings as every accepted ADR:
  `diff <(grep -h '^## ' docs/plan/decisions/0025-telemetry-crate.md) <(grep -h '^## ' docs/plan/decisions/TEMPLATE.md)`
  is empty apart from ordering.
- `grep -c "to be added" CONTRIBUTING.md` returns 0.
- The spike template names a `docs/plan/*.md` section as its result, which matches rule 3 of
  [C-issues.md](../../bootstrap/C-issues.md).

## Notes / references

- Open question: the ADR template file name. `docs/plan/decisions/` holds only `NNNN-slug.md`, and
  [README.md](../README.md) lists the ADR range; `TEMPLATE.md` does not collide with the numbering but
  does not look like its neighbours. An alternative is `docs/plan/decisions/README.md` holding both the
  template and the numbering rule.
- The issue template applies to external contributors; the milestone-scoped issue files of
  `docs/plan/issues/` stay the plan's own format, so the two must not be confused in
  `CONTRIBUTING.md`.
- Existing state: `.github/` holds only `workflows/ci.yml`; `docs/plan/decisions/` holds ADR-0001 to
  ADR-0027 and no template.
