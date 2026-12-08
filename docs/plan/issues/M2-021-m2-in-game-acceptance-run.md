# M2 in-game acceptance run: debug command trigger and recorded result

- Milestone: M2 — Game API + GTA VI adapter (1.0.2.1)
- Labels: owner/dev-a, area/sixm-host, area/sixm-gta6, type/test, platform/windows
- Size: S
- Depends on: M2-011, M2-012, M2-013, M2-017, M2-018
- Budget: B1 (≤ 1 ms per frame)

## Context

The M2 exit in [milestones.md](../milestones.md#m2--game-api--gta-vi-adapter-1021) is a single in-game
run: "a debug command spawns, moves and deletes a ped and a vehicle and prints the local player state
each frame, within B1; unknown build refused with a log line; unit tests on fake PE images pass". The
pieces exist after the issues above; nothing yet drives them in one session, and the plan has no
command surface in M2: the in-game dev console is M6-012 and the developer overlay is resolved to M7
([observability.md open question 4](../observability.md#open-questions)).

So this issue owns two things: the smallest developer-only trigger that executes a fixed command list,
and the recorded run that proves the milestone. It is deliberately the last M2 issue, because it is
also where a missing bolt shows up.

## Scope

- A developer-only command trigger for the fixed list `spawn ped`, `spawn vehicle`, `move both`,
  `seat ped as driver`, `seat ped as passenger`, `delete both`, `print player state each frame`. The
  candidate mechanisms and their trade-offs are in Notes; the chosen one is recorded in
  [game-adapter.md §4](../game-adapter.md#4-flows) before the issue closes.
- `crates/adapters/host/src/config.rs`: the developer-mode flag the trigger is gated on (host config
  already carries `developer mode`).
- Recording the result: a new M2 row in [game-adapter.md §6](../game-adapter.md#6-tests) in-game list
  plus the metrics excerpt for the run.

## Out of scope

- A general console (history, argument parsing for arbitrary natives, autocompletion): M6-012.
- The dev overlay and any drawing: M7.
- Long-run stability, which is the D1 gate in M4-012 (30 minutes, 2 clients, 6 bots).

## Acceptance criteria

- One in-game session on larp, with the trigger enabled in developer mode, does all of: a ped spawns, a
  vehicle spawns, both move to a new position and heading, the ped sits as driver and then as
  passenger, both are deleted, and the local player state is printed once per snapshot read with
  position, heading, velocity, movement, animation, vehicle and seat — the session video or a pasted
  log excerpt is attached to the issue.
- The same run holds B1: `sixm_client_frame_cost_us` p99 ≤ 1000 µs and
  `sixm_client_tick_cost_us` p99 ≤ 600 µs over the run, with the metrics lines pasted into
  [game-adapter.md §6](../game-adapter.md#6-tests).
- The run ends with `sixm_client_spawn_pins_leaked_total == 0`, `sixm_client_spawn_pins_in_flight == 0`
  and no capture left behind (`captured() == false`).
- Unknown-build refusal is demonstrated in the same session family: with the build file renamed, the
  client writes `unsupported_build` with `unknown build <timestamp>/<hash16>`, logs one error line,
  installs no detour, and the game runs untouched ([M2-017](M2-017-dll-status-file-and-phases.md)).
- The unit half of the exit is green in CI: the fake-PE tests of
  [M2-003](M2-003-image-discovery-and-build-id.md) and the synthetic-image scan tests of
  [M2-006](M2-006-native-scan-pdata.md) pass with `cargo test -p sixm-host -p sixm-gta6`.
- The trigger is inert without developer mode: a release build started normally spawns nothing and
  prints nothing (checked by one run of the release DLL).

## Notes / references

- Open question, owner decides before starting: which trigger. Candidates and their costs: (a) a
  command list read from the host config file at startup and executed at fixed frame numbers — needs
  no new wired path beyond `config.rs`, is inert in release, and cannot drive a GUI; (b) a watched
  command file next to the status file, symmetric with
  [observability.md §4](../observability.md#4-the-client-status-file-q15) and reusable for M4 checks —
  needs a small poll on the worker and a file protocol the plan does not define; (c) an environment
  variable holding a semicolon-separated list — simplest, no file handling, but invisible after the
  process starts. This is also the one place where [game-adapter.md §1](../game-adapter.md#1-crates-and-modules)
  has no module for a piece of M2 work; whichever candidate wins, its module goes into that tree so the
  next reader finds it.
- This run is also where [M2-008](M2-008-memory-bounds-checked-reads.md)'s "fault paths exercised in
  game" requirement is satisfied (the deliberately bad pointer, one `BadRead` line, client keeps
  running), rather than in a separate session.
- Decision refs: D15, R2, Q12, [ADR-0021](../decisions/0021-tick-without-fibers.md).
