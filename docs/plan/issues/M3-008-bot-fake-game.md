# `sixm-bot`: fake game implementing `sixm-game-api`

- Milestone: M3 — Network core
- Labels: owner/dev-a, area/sixm-game-api, area/sixm-bot, type/feature
- Size: M
- Depends on: M2-001, M3-004, M3-012
- Budget: none

## Context

`sixm-bot` is the headless client every later test leans on: the M3 exit run, M4's D1 harness, M9's
step-up load test, M6's headless resource tests. It needs a game that never renders and never touches
a native, so the fake lives in `sixm-game-api` behind a `fake` feature rather than in `apps/`, for
three reasons the plan states outright ([networking.md §1](../networking.md#1-crates-and-modules)):
`apps/` holds no logic (rule 6), the fake has three callers, and it belongs in the crate whose traits
it implements. A separate `sixm-fake-game` crate is rejected as premature (YAGNI below a few hundred
lines; split in M9 if it grows).

The fake is also the honest test of the trait set M2-001 defines: anything the client needs that the
fake cannot fake is either a leak of game concepts into core crates or a missing trait method.

## Scope

- `crates/core/game-api/src/fake.rs`: `FakeGame` implementing `Game`, `World`, `Entity`, `Ped`,
  `Vehicle`, `Player`, `Camera`, `Input`, `Tick` and `Frame`, with the `fake` feature in
  `crates/core/game-api/Cargo.toml`. Movement is kinematic and deterministic: a pose integrated from
  the input the bot supplies, no RNG, no wall clock, time advanced only through `sixm_telemetry`'s
  `Clock`.
- `apps/bot/src/main.rs`: args and config only.
- `apps/bot/src/run.rs`: session bring-up — connect through `sixm-net`, admit, tick pump, outcome.
- `apps/bot/src/scenario.rs`: the `idle` and `walk` scenarios.
- `apps/bot/src/report.rs`: summary output and position-log teardown for the owner role the bot writes
  for its own ped, using the writer from M3-012.
- `apps/bot/Cargo.toml`: `sixm-game-api` with the `fake` feature.

## Out of scope

- The `--record` and `--replay` drivers, and the `join_leave` and `load_step` scenarios
  (M3-022 and M9-003).
- Anything that needs a real game: the tick carrier, the invoker, spawning through natives (M2).
- A rendered view: the bot writes the owner role only, because its rendered view is nobody's evidence
  ([observability.md §6.2](../observability.md#62-file-format)).
- The client frame budget: the bot's tick pump is not the B1 path; the B1 proxy bench
  (`client_frame_80_entities`) belongs to the M4 client frame issue.

## Acceptance criteria

- `cargo test -p sixm-game-api --features fake` compiles `FakeGame` against every trait and a test
  drives one deterministic 60-tick walk, asserting the same positions twice from the same input.
- A bot connects to a developer-mode server and appears to a second bot: the second bot's log shows
  `PlayerJoined` and a nonzero remote entity count within 2 s (networking tests row 11).
- `sixm-bot --scenario idle --server <addr> --duration 60s` runs 60 s with p99 tick jitter below one
  tick and writes one owner-role position log that the reader from M3-012 accepts and reports
  `matched > 0` for.
- `sixm-bot --scenario walk` produces movement the server sees as legitimate: no validation rejection
  and no take-back in the server log.
- `sixm-bot` has no page, no native id, no address, no `third_party` path (layering rules 2 and 6) and
  `cargo xtask layering` passes; the bot binary contains no game-specific code (rule 5).
- `cargo clippy --workspace --all-targets -- -D warnings` clean with the `fake` feature enabled.

## Notes / references

- Two module trees describe `apps/bot`: [networking.md §1](../networking.md#1-crates-and-modules)
  lists `main.rs`, `scenario.rs`, `loadtest.rs`, `record.rs`, while
  [observability.md §P1](../observability.md#p1-crates-and-modules) lists `main.rs`, `run.rs`,
  `scenario.rs`, `replay.rs`, `capture.rs`, `report.rs`. This issue uses the observability tree for
  the driver modules, because that document owns the record/replay work, and adds nothing from the
  networking tree beyond `loadtest.rs`'s M9 slot. The conflict is reported to the plan owner; nothing
  in this issue depends on resolving it beyond file names.
- The fake game is the only implementation of the traits that exists before M2-010 through M2-013; if
  a trait method can only be implemented against a native, that is a finding for M2-001's review, not a
  reason to weaken the trait.
- Position-log wiring for a real client and an observer role is M4-009 (observability work order row
  12's wire half).
