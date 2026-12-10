# Multi-instance services: trigger check against measured capacity

- Milestone: M9 — Scale
- Labels: owner/dev-b, area/sixm-central, area/services, type/chore, status/provisional
- Size: S
- Depends on: M8-010
- Budget: none

## Context

[ADR-0035](../decisions/0035-single-instance-services-v1.md) decides single-instance services
for v1 and moves multi-instance (shared rate-limit store, sharding) to Later — but only
against named triggers, checked against measurements rather than vibes. M8-009/M8-010 used to
defer this to "M9" with no issue; this issue is the check that deferral pointed at. It is
deliberately a decision issue: its expected outcome is recording "Later" with numbers.

## Scope

- Re-run or cite M8-010's recorded runs (2,000 and 20,000 servers; browse at 500 launchers)
  and evaluate ADR-0035's three triggers, one line each with the measured number:
  listed-server count vs 20,000; browse p99 vs 100 ms at the §7 load; availability requirement
  vs the §13 restart-and-restore posture.
- If no trigger fires: record the outcome in services.md §6.2's capacity note (date, numbers,
  "single-instance stands; recheck at next load test") and close. No design work.
- If a trigger fires: write the design (shared counter store choice with the same
  derivation discipline as services.md §2.1, sharding key, migration path from in-process
  counters) as a proposal section in services.md plus follow-up issues — do not build it
  inside this issue.

## Out of scope

- Building multi-instance anything (ADR-0035: entered by trigger, designed on entry).
- Game-server scaling (M9-001…M9-011's other issues); this is services only.
- Changing M8's in-process counters retroactively.

## Acceptance criteria

- services.md §6.2 carries the trigger table: trigger, threshold, measured value, fired
  yes/no, date. Every "no" cites the M8-010 run it came from (run id/date), not an estimate.
- If any trigger fired, the design proposal exists in services.md and names the follow-up
  issues; if none fired, the table says "Later stands" and no speculative design text was added.
- `cargo clippy` unaffected (docs + measurement citation only); no code changed.

## Notes / references

- Related: [ADR-0035](../decisions/0035-single-instance-services-v1.md),
  [services.md §6.2](../services.md#62-heartbeat), M8-010 (the measurements).
