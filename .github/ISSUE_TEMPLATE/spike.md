---
name: Spike
about: Time-boxed investigation that ends in a written result, not production code
title: ""
labels: type/spike
---

**Milestone:** set the GitHub milestone field (M0-M10).

## Context

Why this question is open now, which plan docs and ADRs it touches, and what
decision depends on the answer.

## Question

The single question this spike answers, stated so a yes/no or a measured
number can settle it.

## Time box

Time box: _ days, ending _ (date). If the box runs out, stop and write up
what is known and what is still unknown.

## Throwaway artefact allowed

Throwaway code or measurements allowed to answer the question: _ (name the
crate, branch, or scratch area). Throwaway code is evidence for the result,
not production code to merge.

## Acceptance criteria

- [ ] The question is answered by evidence (a measurement, a log, or a
  throwaway run), not by a guess.
- [ ] The mandatory Result field below is filled in.

## Risk and decision refs

Risks `R1-R12` and locked decisions `D1-D18` this touches, from
`docs/bootstrap/00-context.md` (risks are listed in `docs/plan/risks.md`).
Write `none` if it touches neither, and say why.

## Result (mandatory)

- `docs/plan/*.md` section that receives the answer: _ (exact file and
  section heading, for example `docs/plan/observability.md` §4).
- ADR amended: _ (ADR number and `docs/plan/decisions/NNNN-<slug>.md` file,
  or the new ADR created if a decision follows).
