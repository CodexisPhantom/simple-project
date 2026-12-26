# ADR-0015: Performance budgets are requirements

## Status
Accepted

## Context
FiveM's overhead is a known complaint; SixM aims to beat it ([fivem-baseline.md](../fivem-baseline.md)).
Source: `docs/bootstrap/00-context.md` D15.

## Decision
Client: <= 1 ms CPU per frame added to the game thread; <= 150 MB extra RAM without UI; CEF
processes get their own budget (initial <= 250 MB, measured in M1 spike 8). Server: fixed 30 Hz
tick (initial) with a per-tick CPU budget; no allocation in hot loops; structure-of-arrays plus
generational ids, no ECS framework in v1. Every hot path has a criterion benchmark; a budget
regression fails review.

## Consequences
- Measurement methods in [performance.md](../performance.md).

## Amendment (2026-12-26): four pages, whatever they need
The owner decided what gives way if four pages need more than the initial 250 MB: the budget, not the
pages. `max_pages` stays 4 for every player, and B4 becomes what the first run in the game measures.
From then on a regression against that number fails review, as for the others.

## Alternatives rejected
- Optimize later: retrofitting data layout is a rewrite.
- ECS framework (bevy_ecs): scheduler overhead and a large dependency for a fixed set of entity kinds.
