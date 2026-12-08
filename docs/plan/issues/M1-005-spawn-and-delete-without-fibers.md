# Spike 5: spawn and delete ped and vehicle without fibers

- Milestone: M1 — Research spikes
- Labels: owner/dev-a, area/sixm-gta6, type/spike, platform/windows
- Size: M
- Depends on: M1-004
- Budget: B1 (≤ 1 ms per frame)

## Context

GTA VI has no `CREATE_PED`: the create natives are async, return a task object, and need a task type
token bound to the calling script program, and the task must be pinned until it finishes or the script
runtime reclaims it (`third_party/vicehook/docs/SPAWNING.md:14-40`, `:34`). This is R2, the first hard
blocker for D1, and [ADR-0021](../decisions/0021-tick-without-fibers.md) bets that a polled state
machine on the carrier thread is enough — that no OS fiber is needed, which is also the reason the
scheduler in [scripting.md](../scripting.md) has no fiber concept.

Nothing about the pin ledger, the timeout, the late list or the model request has run. The D1 join
budget ("a join or leave visible within 2 s", D1) depends on the measured spawn latency, and R4's
entity limits are a build data field nobody has filled.

## Scope

- `crates/adapters/gta6/src/spawn.rs`: the polled state machine of
  [game-adapter.md §14](../game-adapter.md#14-spawn-delete-and-move-polled-state-machines) — Requested,
  ModelWaited, TokenResolved, Created, Polled, Late, Read, Done / Failed — the pin ledger, the late
  list polled every 30 frames, the in-flight rate limit, and the leaked-pin counter.
- `crates/adapters/gta6/src/program.rs`: TLS slot scan for the script context, the program's type table
  walk, the strong handle table resolution.
- `crates/adapters/gta6/src/models.rs`: 64-bit model keys, request and release, the `HAS_MODEL_LOADED`
  wait.
- A delete path that stops moving, waits out an in-flight create, calls `DELETE_ENTITY` and confirms
  with `DOES_ENTITY_EXIST` for up to 60 frames.
- `crates/adapters/gta6/benches/spawn_step.rs`: one poll iteration.
- In-game measurement behind the `spike` feature: spawn and delete one ped and one vehicle, 20 times
  each, with per-phase timestamps; one deliberate timeout to force a late-list entry; a burst of 8
  spawns in one tick to test the rate limit; a probe of how many extra peds and vehicles the client can
  hold before the game complains.

## Out of scope

- Moving remote entities and seating a ped in a vehicle as a passenger: M2-013.
- The `sixm-game-api` spawn ticket type and the Lua yielding wrapper: M2-012, M6.
- Interest management's N: the limits measured here are consumed by
  [networking.md §8](../networking.md#8-interest-management-r4) in M4, not decided here.
- Any fiber implementation: if a fiber turns out to be required, the spike writes the finding and
  ADR-0021 is amended; the fiber itself is M2 work inside `sixm-gta6`.

## Acceptance criteria

- In-game: one ped and one vehicle spawn from the carrier with no fiber, appear, and delete cleanly, 20
  times each with zero crashed processes. Recorded in [game-adapter.md §14](../game-adapter.md#14-spawn-delete-and-move-polled-state-machines).
- **Measured spawn latency** (request to `Done`, wall clock) p50 and p99 for ped and vehicle, recorded in
  §14 and compared against the 2 s D1 join budget, with the model-loading share of it named separately
  so the re-plan can decide whether `REQUEST_MODEL` needs its own budget (§7 spike dependencies, row 7).
- In-game: the forced timeout produces exactly one late-list entry, the pin stays held, the leaked-pin
  counter reads 1, and the entry is reported in the log; recorded in §14 and as the definition of the
  metric in [observability.md §5.2](../observability.md#52-client-counters-sampled-or-recorded-on-the-game-thread).
- In-game: the burst of 8 spawns in one tick is limited to the configured in-flight count, with the
  remainder queued and none dropped; recorded in §14.
- **Measured entity limit**: the largest number of additional peds and of additional vehicles the client
  held while every entity still existed, written into the `[limits]` block of the build file
  (`max_remote_peds`, `max_remote_vehicles`, `max_remote_objects`), above which the value stays
  `to measure` with a note. Answers open question 6 and closes the measurement half of R4.
- `cargo bench -p sixm-gta6 --bench spawn_step` reports one poll iteration and the number is recorded in
  §14 against the ≤ 10 µs *initial* per iteration.
- In-game: an entity handle read after a few hundred ticks still resolves through `DOES_ENTITY_EXIST`, or the
  probe records that it does not; the answer to open question 1 is written into §14 and §12 with its
  cost implication.
- Written result: a "Spike 5 result" subsection in §14, the `[spawn]`, `[spawn.ped]`, `[spawn.vehicle]`,
  `[program]` and `[models]` blocks of the build file filled with measured values, and
  [ADR-0021](../decisions/0021-tick-without-fibers.md) confirmed or amended (no fibers, or a fiber
  confined to `sixm-gta6`); [ADR-0020](../decisions/0020-fault-policy.md)'s entity-handle check confirmed
  as the fault barrier it claims. Answers Q10, Q11 and Q12 of
  [answers-A.md](../../bootstrap/answers-A.md) and R2, R11, plus the limits half of R4 in
  [risks.md](../risks.md).

## Notes / references

- Never call a create native with a zero or guessed token: a wrong token crashes later rather than at
  once (`docs/SPAWNING.md:147-150`, gotcha 14). A missing task type is an error, not a fallback.
- Unpin exactly once, after the status byte says done; early unpin corrupts the script heap
  (`docs/SPAWNING.md:118-120`).
- The constant `-15793149` (`0xFF0F0403`) for peds and `0x10100` for vehicles is recorded verbatim; if a
  kind is rejected, the record says which, and it becomes a per-kind template (open question 5).
- Sizing: the work order sizes this M (row 6). The model-request and entity-limit probes are what make
  it M; drop the limit probe to the M4 measurement if the machine runs short, and say so in the result.
- Owner label: dev-a, per [risks.md](../risks.md) (game side satisfies R2).
