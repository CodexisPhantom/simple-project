# mimalloc benchmark and decision

- Milestone: M9 — Scale
- Labels: owner/dev-b, area/server, area/performance, type/spike, status/provisional
- Size: S
- Depends on: M0-004, M3-006, M9-003
- Budget: B5 (<= 16.6 ms CPU per tick), B8 (0 allocations per tick), server RAM ceiling 8 GB

## Context

ADR-0016 settles the server allocator conditionally: "mimalloc, kept only if a benchmark shows a gain".
The condition has never been tested, and it cannot be tested before the tick and the world exist. M9 is the
first milestone with a 128-session server and a step-up run to put a number on it, and it is also the last
milestone before the scale result is published, so the answer has to be settled here.

The interesting quantity is not allocation speed in isolation. B8 says the steady-state tick allocates
nothing, so allocator choice can only matter on the paths that do allocate: session setup, resource load,
buffer pools growing to their high-water mark, and the tokio thread's datagram handling. If the steady
state really has zero allocations, mimalloc may legitimately show no gain — and then it is dropped, per
ADR-0016, rather than kept as a superstition.

## Scope

- A measurement harness that does not need production code: a criterion bench of representative
  allocation patterns and, more importantly, the two existing tick benches
  (`world_tick_empty` in `crates/core/world/benches/`, `snapshot_build_128` in
  `crates/core/sync/benches/`) plus one M9-003 step-up run, each measured with the system allocator and
  with mimalloc.
- The switch itself behind the smallest thing that can be reverted: a `[features]` entry or a build flag on
  `apps/server` that installs the global allocator.
- Measure what B5 and the RAM ceiling care about: tick p50/p99/max, RSS at each step of the run, and the
  peak of the breaking step.
- Written result: the numbers table and the keep-or-drop decision go into ADR-0016 as an amendment to its
  Consequences section, and the losing configuration is deleted, not left behind a flag that nobody runs.

## Out of scope

- The client DLL. Its allocator is the game's; the client is a guest in another process and ADR-0016's
  sentence is about the server.
- A jemalloc or tcmalloc comparison. One alternative is enough to answer a yes/no question, and adding a
  second doubles the build matrix for no additional decision.
- Per-thread arenas, allocator tuning flags or a custom `GlobalAlloc` wrapper.
- Removing the allocations that remain. That is M9-011.

## Acceptance criteria

- A number for each side: tick p50/p99 and RSS at 8, 32, 64 and 128 players, system allocator versus
  mimalloc, both from the same machine profile and the same recordings, in one table.
- The decision is recorded with its threshold before the numbers are read. Proposed, for the owner to
  confirm: keep mimalloc only if tick p99 improves by >= 5% or RSS falls by >= 5% at the highest step that
  fits all budgets; otherwise drop it.
- ADR-0016's Consequences section carries the measured table and the decision, and
  `cargo xtask layering` plus a clean `cargo build --workspace` still pass with the outcome applied.
- [../performance.md#budgets](../performance.md#budgets) needs no edit if mimalloc is dropped; if it is
  kept, the B5 and B8 rows point at the ADR amendment.
- If mimalloc is dropped, the dependency disappears from `[workspace.dependencies]` and the server binary
  builds without it; a fresh `cargo tree -p sixm-server | grep mimalloc` returns nothing, quoted in the
  pull request.

## Notes / references

- Spikes that can change this issue: none. The server process is not reached by any M1 spike: spikes 1–12
  cover the game side, the DLL's transport and the present path. The server runs on Linux with no game
  loaded (layering rule 5 of [../architecture.md#layering-rules](../architecture.md#layering-rules)).
- Note the tension this issue sits in: if M9-011 succeeds, B8 makes the allocator choice nearly
  irrelevant, and the honest answer may be "no measurable gain, dropped". That is a valid outcome and the
  one ADR-0016 pre-committed to.
- Measurement order matters: run this after M9-003 exists (it needs the step-up) and read tick p99 from the
  server's own histogram, not from the bot side.
- Durability: `world_tick_empty` at <= 50 µs and `snapshot_build_128` at <= 1.5 ms are the two budgets that
  must not move; if either changes under mimalloc, the pull request says by how much and whether the bench
  budget comment is updated.
- Related: ADR-0015 (budgets are requirements), ADR-0016 (base stack, the allocator sentence),
  [../performance.md#m9-method-max-players-per-process](../performance.md#m9-method-max-players-per-process)
  step 5.
