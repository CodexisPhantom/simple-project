# Hot-path allocations: removal and CI regression gates

- Milestone: M9 — Scale
- Labels: owner/dev-b, area/xtask, area/ci, type/chore, status/provisional
- Size: M
- Depends on: M0-004, M4-002, M9-003
- Budget: B8 (0 allocations per tick in steady state), B5 (<= 16.6 ms CPU per tick)

## Context

Two promises are unwritten in code. B8 of [../performance.md#budgets](../performance.md#budgets) says "0
allocations per tick in steady state" and its measurement column says "counting allocator in a test build of
the server tick" — no such build exists. ADR-0016 says "no allocation in hot loops" and
[../architecture.md#one-server-tick](../architecture.md#one-server-tick) ends with "No step allocates in
steady state: buffers are pooled per session". Work-order row 26 of
[../networking.md#5-work-order](../networking.md#5-work-order) is the issue that makes both true and keeps
them true: "hot-path allocation removal, criterion regression gates in CI", and its test row reads "every
bench above becomes a CI gate".

M9-011 and M0-004 are different halves of one mechanism. M0-004 builds the harness and a gate for the benches
that exist at M0; this issue turns every bench of the subsystem documents into a gated budget and adds the
allocation assertion, without which B8 is a hope.

## Scope

- A counting allocator available to tests and the benches only: a `#[cfg(feature = "alloc-count")]` global
  allocator that counts total and per-tick allocations, and a test that runs the server tick for 10 000 ticks
  and asserts zero. Where it lives is an open question (see Notes): the plan names no module for it.
- Remove the allocations the count finds, in the modules the tick visits:
  `crates/core/world/src/tick.rs`, `crates/core/sync/src/snapshot.rs`, `crates/core/sync/src/baseline.rs`,
  `crates/core/sync/src/delta.rs`, `crates/core/sync/src/interest.rs`, `crates/core/sync/src/budget.rs`,
  and the receive path of `crates/core/net/src/datagram.rs`. Pools are per session, grown at join and never
  after ([../architecture.md#one-server-tick](../architecture.md#one-server-tick)).
- Every bench of [../networking.md#6-tests](../networking.md#6-tests) and
  [../observability.md#p6-tests-and-benches](../observability.md#p6-tests-and-benches) becomes a gated entry
  with its budget:
  `bitbuf_roundtrip` (10 ns), `quantize_roundtrip` (10 ns), `encode_ped_record` (100 ns),
  `encode_vehicle_record` (150 ns), `decode_record` (60 ns), `send_datagram_1k` (400 ns),
  `world_tick_empty` (50 µs), `grid_nearest_64` (50 µs), `interest_select_2048` (50 µs),
  `snapshot_build_128` (1.5 ms), `validate_update` (200 ns), `client_frame_80_entities` (1 ms), plus the
  four telemetry benches of the observability plan.
- Extend the gate of M0-004 from "criterion versus stored baseline, 10% regression" to "criterion versus
  stored baseline and versus the absolute budget in the table": a bench inside the gate fails either when it
  regresses 10% or when it exceeds its budget at all, and the failure message says which of the two.
- Document the two thresholds in one place a reviewer can read: the budget table moves from prose in two
  subsystem documents into machine-readable form (a TOML next to the gate) that the gate reads and the docs
  cite, so a budget number cannot drift between the document and the job.

## Out of scope

- The benches themselves: each was written by the issue that owns its path. This issue gates them.
- Client-side allocation counting (the game's allocator is not ours) and the launcher.
- Any performance fix that is not an allocation fix. Speed is M9-007 to M9-009.
- A dashboard, history graphs or a database of results.
- Turning the gate's threshold: 10% is M0-004's number and stays until a measurement says otherwise.

## Acceptance criteria

- `cargo test -p sixm-server --features alloc-count` runs the tick for 10 000 ticks at 128 bots' worth of
  entities and asserts 0 steady-state allocations; the test name and its failure message name the first
  allocating call site.
- The same harness run over a join and a leave shows allocations only in the join and leave windows, which
  proves the counter is measuring and not silently zero.
- Each bench listed in Scope appears in the gate with its numeric budget, and the gate fails when a bench
  exceeds its budget: demonstrated once by a deliberate 2x slowdown of one bench and a red job, transcript in
  the pull request.
- The 10% regression rule still works alongside the absolute rule: a deliberate 15% regression on a bench
  far under its budget still fails, quoted.
- `cargo xtask layering` and a clean `cargo build --workspace` pass with the counting allocator behind its
  feature, and the feature is off by default so release builds are unaffected: a default-features
  `cargo build -p sixm-server` produces a binary whose tick test without the feature is absent, shown by the
  test being filtered out of the run.
- The budget table exists as one file the gate reads, and the two subsystem documents link to it instead of
  restating numbers; `grep` for a stale number returns nothing.
- [../performance.md#how-each-budget-is-measured](../performance.md#how-each-budget-is-measured)'s B8 row
  names the test that now enforces it.

## Notes / references

- Spikes that can change this issue: none. Allocation counting happens inside the server process and the
  benches; no M1 spike touches it. M1-006 can change which transport allocates, and if a relay exists the
  client side allocates more — the client path is out of scope here and M9-010 owns the transport question.
- Open question, for the owner: where the counting allocator lives. No module tree in the plan names one. The
  candidates are a feature-gated module in `sixm-telemetry` (it already owns "counters that are cheap to
  record"), a module in `sixm-common`, or a `#[cfg(test)]` global in `apps/server` — the last breaks rule 6
  of [../architecture.md#conventions-inside-every-crate](../architecture.md#conventions-inside-every-crate)
  (apps hold no logic), so it is listed only to be rejected.
- Overlap with M0-004, stated so neither issue duplicates the other: M0-004 builds the criterion harness, the
  stored baseline and the 10% rule for the benches that exist at M0. This issue adds the absolute budget rule,
  the machine-readable budget table, and the allocation assertion. If M0-004's gate is already table-driven
  when this issue starts, the work here shrinks to the allocation half and the size drops toward S.
- Open question: whether the 4 096-entity case M9-001 may add gets a budget in the same table. It should, if
  it exists, so the table is complete rather than partially added.
- Related: ADR-0015, ADR-0016, [../performance.md#budgets](../performance.md#budgets),
  [../networking.md#5-work-order](../networking.md#5-work-order) row 26.
