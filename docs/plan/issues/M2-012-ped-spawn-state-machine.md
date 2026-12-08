# Spawn state machine for peds, late-pin list, pin ledger

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-gta6, type/feature, platform/windows
- Size: M
- Depends on: M1-005, M2-007, M2-008, M2-002, M0-008
- Budget: B1 (≤ 1 ms per frame; ≤ 10 µs per poll iteration, initial)

## Context

GTA VI has no `CREATE_PED`: the create natives are async, return a task object, and need a task type
token bound to the calling script program. The task must stay pinned until it reports done, or the
script runtime reclaims it, and an early unpin corrupts the script heap
([game-adapter.md §14](../game-adapter.md#14-spawn-delete-and-move-polled-state-machines),
R2, `third_party/vicehook/docs/SPAWNING.md:14-40`). With no fibers
([ADR-0021](../decisions/0021-tick-without-fibers.md)) the machine advances once per tick, which is
what this issue builds: request, model wait, token resolution, create, pin, poll, read, unpin, with a
late list for tasks past 300 frames and a pin ledger that counts what leaked.

Zero leaked pins over the 30-minute D1 test is a first-class requirement (Q12 in
[answers-A.md](../../bootstrap/answers-A.md)), and the pin ledger is the counter that makes it
checkable.

## Scope

- `crates/adapters/gta6/src/spawn.rs`: `SpawnState`, `SpawnTask::step`, `SpawnContext`, `spawn_ped`,
  `PinLedger` (in flight, late, leaked), the rate limit, the late list and its `late_poll_frames`
  cadence.
- `crates/adapters/gta6/src/program.rs`: the task-token lookup and strong-handle resolution the
  machine needs (shared with M2-008).
- `crates/adapters/gta6/src/models.rs`: 64-bit model keys, request and release.
- `crates/adapters/gta6/benches/spawn_step.rs`: the `spawn_step` benchmark.
- `crates/adapters/gta6/src/world.rs`: `World::spawn_ped`, `World::spawn_status`.

## Out of scope

- Vehicles: M2-018 uses the same machine with a different template and task type hash.
- Moving and deleting: M2-013.
- Fibers, if M1-005 shows they are needed: they would live here, resumed only on the carrier thread,
  and [ADR-0021](../decisions/0021-tick-without-fibers.md) is updated
  ([game-adapter.md OQ8](../game-adapter.md#open-questions)).
- Remote spawn decisions: interest management, M4-005 and M4-007.

## Acceptance criteria

- `cargo test -p sixm-gta6` covers every transition of
  [game-adapter.md §14](../game-adapter.md#14-spawn-delete-and-move-polled-state-machines) with a fake
  invoker and a fake memory table: `model_timeout_fails_without_calling_create`,
  `no_task_token_never_calls_create` (a program without the type hash),
  `pin_returning_zero_is_pin_failed`, `error_object_fails_the_task`, `poll_advances_one_step_per_tick`,
  `task_past_timeout_moves_to_the_late_list`, `late_task_completing_is_read_and_unpinned`,
  `late_task_never_completing_counts_a_leaked_pin`, `rate_limit_bounds_spawns_per_tick`.
- `cargo test -p sixm-gta6` includes `handle_reaches_the_caller_only_after_unpin_and_exists` and
  `unpin_is_called_exactly_once` (a fake unpin that counts).
- `cargo bench -p sixm-gta6 --bench spawn_step` reports `spawn_step` ≤ 10 µs per poll iteration
  (*initial, tune in M2*), with the number written into
  [game-adapter.md §14](../game-adapter.md#14-spawn-delete-and-move-polled-state-machines).
- In game, the debug command spawns a ped that appears, `sixm_client_spawn_pins_in_flight` never
  exceeds the rate limit, `sixm_client_spawn_pins_leaked_total` stays 0, and
  `sixm_client_spawn_latency_ms` is recorded — that number is what
  [networking.md open question 3](../networking.md) waits for and what the D1 2 s join budget is
  re-derived from ([networking.md](../networking.md#open-questions)).
- In game, one forced timeout (a model that never loads) shows a late task in the ledger and a counted
  leak, matching M1-005's recorded behaviour.
- `[limits]` in `data/builds/<id>.toml` is measured rather than `to measure`: how many remote peds the
  client shows before the game degrades (R4, [game-adapter.md OQ6](../game-adapter.md#open-questions)),
  with the method and the number in the PR.

## Notes / references

- The "no token, never guessed" rule is the expensive one: a wrong token crashes later, not at once
  (digest gotcha 14), so the machine refuses instead of trying 0.
- Open question ([game-adapter.md OQ5](../game-adapter.md#open-questions)): what the ped cell-9
  constant and the 14-cell template mean. Recorded verbatim; if M1-005 shows the game rejects them for
  some ped kinds, they become per-kind templates in build data.
- Open question ([game-adapter.md OQ1](../game-adapter.md#open-questions)): handle stability. If a
  handle is not stable, `SpawnStatus::Done` carries a re-resolve step and the poll bench grows.
- Decision refs: [ADR-0021](../decisions/0021-tick-without-fibers.md), [ADR-0020](../decisions/0020-fault-policy.md),
  R2, R4, D15.
