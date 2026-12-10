# D1 exit test script and recorded run

- Milestone: M4 — Sync v1 = MVP
- Labels: owner/dev-a, owner/dev-b, area/xtask, area/bot, type/test, platform/windows
- Size: M
- Depends on: M4-001, M4-002, M4-003, M4-004, M4-005, M4-006, M4-007, M4-008, M4-009, M4-010, M4-011, M4-013, M4-014, M4-015, M4-016
- Budget: B1 (<= 1 ms per frame), B3 (<= 150 MB without UI), B5 (<= 16.6 ms CPU per tick), B6 (3950 B/s downstream per client)

## Context

M4 is the D1 MVP ([ADR-0001](../decisions/0001-mvp-scope.md),
[00-context.md D1](../../bootstrap/00-context.md)), and D1 is closed by *a recorded run*, not by an
opinion. Everything the milestone builds is measured here at once: the wire
([networking.md](../networking.md)), the ownership and validation rules
([§7](../networking.md#7-ownership-model)), the position log and its comparison
([observability.md §6](../observability.md#6-the-d1-position-log)), and the recording that makes a failure
reproducible ([observability.md §7](../observability.md#7-netcode-record-and-replay)). Networking
work-order row 22 is the harness, observability work-order row 14 is the run and the published numbers.

Two people own this issue because it cannot be run by one: two real clients on two machines plus six bots,
with both ends of the log compared.

## Scope

- The run script: six bots via `sixm-bot --scenario d1 --bots 6`
  ([M4-010](M4-010-bot-recording-and-replay.md)) on the simulated 100 ms RTT / 1 % loss link (M3-009), a
  dev server (developer mode, 8-player cap, M3-005), and the two real clients following
  a documented 5-step procedure (join, walk together, drive together, passenger swap, quit and rejoin).
  Step 0 is new and load-bearing: the dev server starts from the
  [M4-016](M4-016-server-entity-creation-and-spawned-message.md) seed config, which creates the shared
  car and the parked car server-side before anyone connects ([networking.md §7.6](../networking.md#76-entity-creation-server-authoritative-spawn));
  the run starts only after a bot confirms both seeded vehicles are visible in its interest set.
  No client-created vehicle may substitute for the seed: client creation is default-deny in v1.
- Position logging on for all eight participants, recording on for the server and the two clients, and
  `SIXM_METRICS_INTERVAL_MS=10000` so the B1 window is the one [performance.md](../performance.md#how-each-budget-is-measured)
  names.
- The session directory: `%LOCALAPPDATA%\SixM\sessions\<session-id>\` as
  `sixm_telemetry::paths::session_dir` defines it, holding the eight position logs (~42 MB by the estimate
  of [§6.2](../observability.md#62-file-format)), `metrics.jsonl` and `summary.json` per bot, the
  `.sixmrec` captures, and `exit-test.json`.
- The comparison run: `cargo xtask exit-test --session "<session dir>"` from
  [M4-014](M4-014-xtask-exit-test-cli.md), with the strict report mode; the four side conditions of
  [observability.md §6.3](../observability.md#63-comparison-and-the-d1-thresholds) are asserted by the
  same invocation.
- The written close-out: the markdown table, the milestone checks below, and the session directory path.

## Out of scope

- The comparison maths and the CLI: [M4-009](M4-009-position-log-wiring.md),
  [M4-014](M4-014-xtask-exit-test-cli.md).
- Fixing what the run finds. A violation opens its own bug against the owning M4 issue; it does not
  enlarge this one, except where the fix is a config value.
- The M9 step-up curve and the FiveM comparison.
- The launcher (M5): the two real clients are started by hand in M4.
- Linux client, Proton and VIctory: M10.

## Acceptance criteria

- 2 real clients + 6 `sixm-bot`s, a 30-minute session at 100 ms simulated round-trip time, no crash, remote position error ≤ 0.5 m on foot and ≤ 2 m in a vehicle (measured by comparing the owner's log with the observer's log), a join or leave visible to others within 2 s.
- Proved by one command over the recorded run: `cargo xtask exit-test --session
  "%LOCALAPPDATA%\SixM\sessions\<session-id>"` exits 0 in the strict report mode and prints the per-kind
  table (count, matched, gaps, mean, p50, p95, p99, max, the 20 worst samples) plus the join checks.
- Additional milestone check 1, zero leaked spawn pins: `sixm_client_spawn_pins_leaked_total` is 0 on all
  eight participants at the end of the run, and no participant has a late-pin entry left in
  `crates/adapters/gta6/src/spawn.rs`'s ledger.
- Additional milestone check 2, B1 held: `sixm_client_frame_cost_us` p99 <= 1000 µs on both real clients
  over the last 20 minutes of the run.
- Additional milestone check 3, B3 held: `sixm_client_ram_private_mb` <= 150 on both real clients, as a
  delta against the same layer without the SixM DLL, measured at menu, after connect and at the end.
- No crash: no crash record in `dumps\` and no client or server exit code other than 0 for any participant
  ([observability.md §3](../observability.md#3-client-crash-handling)).
- The clock check passes: the worst `CLOCK` uncertainty of every observer is inside one tick, so the
  comparison is admissible ([observability.md §6.1](../observability.md#61-timeline)).
- B5 held alongside: `sixm_server_tick_us` p99 <= 16 600 µs with no overrun counter above zero in the last
  10 minutes ([observability.md §5.3](../observability.md#53-server-counters)); B6 read from the client
  counters against [networking.md §10.2](../networking.md#102-the-d1-case-8-players-2-real--6-bots).
- The run is reproducible: a second 5-minute run at the same simulated conditions, in its own session
  directory, also exits 0, so the gate is not a one-off; and the 30-minute session can be replayed
  offline from its captures through [M4-010](M4-010-bot-recording-and-replay.md)'s driver.
- The artefacts exist where this issue says they do: the session directory contains eight position logs,
  the captures, `exit-test.json` and the bot reports, and the directory path is quoted in the pull request
  with the table.
- The procedure is written down: the two-client steps and the bot command are in the pull request body, so
  a third person can repeat the run without asking.

## Notes / references

- Deliberate label deviation: the template asks for exactly one owner label, and the frozen id table
  assigns M4-012 to dev-a and dev-b, so both appear. Splitting it would leave the exit gate with two
  half-runs and no recorded result.
- Where the numbers are published is an open question: [observability.md](../observability.md) work-order
  row 14 says "publish the numbers" without naming a place, and M9-006 publishes the scaling curve next to
  [fivem-baseline.md](../fivem-baseline.md). This issue proposes the M4 exit note of
  [milestones.md](../milestones.md) plus the session directory path, and adds a
  `docs/plan/fivem-baseline.md` row only if the numbers are meant to be compared with FiveM there.
- The 2 s join budget is the risky part of the threshold ([§3](../networking.md#3-handshake-and-sessions)):
  1.5 s of it is the async spawn, measured in spike 5 (M1-005) and M2. If the run shows more, the milestone
  needs an explicit decision, not a moved threshold: [ADR-0001](../decisions/0001-mvp-scope.md) says the
  thresholds are initial and tuned in M4, so a change is an ADR amendment with the measurement attached.
- A run that fails on the D1 thresholds reopens the levers in order
  ([§5.5](../networking.md#55-quantization-against-the-d1-thresholds),
  [§10.3](../networking.md#103-64-and-128-players)): 30 Hz remote snapshots, then one extra bit per ped
  axis, then a lower `n_ped`.
- The long-run check is the same one [game-adapter.md §6](../game-adapter.md#6-tests) names for the adapter:
  30 minutes, 2 clients and 6 bots, zero leaked pins, zero un-released input captures, no dump.
