# `sixm-bot`: `--record`, `--replay` drivers and the `join_leave` scenario

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-bot, type/feature
- Size: M
- Depends on: M3-008, M3-014, M3-020, M3-021
- Budget: none

## Context

A capture is only useful if a bot can produce one and consume one without a developer writing code.
The drivers are the interface the later milestones use constantly: the M4 rubber-banding measurement
replays a recorded trace, the determinism check replays the same file twice, and the M9 load test
replays one client-to-server stream across a hundred connections with a stagger
([observability.md §7.5](../observability.md#75-replay-and-determinism)).

`join_leave` is the second named scenario and the M3-level version of D1's "join or leave visible within
2 s": it connects, stays, disconnects and reconnects inside and outside the 30 s window, which is the
only way to exercise the session retention path before M4's spawn machinery exists.

## Scope

- `apps/bot/src/replay.rs`: the `--replay` driver — `VirtualClock` from M3-020, `ReplayTransport`,
  digest output from M3-021, the exit codes of
  [observability.md §7.6](../observability.md#76-version-policy-and-failure-cases).
- `apps/bot/src/capture.rs`: the `--record` wiring — `--record <path>`, `--record-max-mb`, the label
  written into the header.
- `apps/bot/src/scenario.rs`: the `join_leave` scenario (connect, stay, leave, reconnect inside the
  window, leave, reconnect outside it).
- `apps/bot/src/main.rs`, `apps/bot/src/run.rs`, `apps/bot/src/report.rs`: dispatch of the new flags,
  and the summary fields the drivers add (records written, records dropped, divergence count, digest
  path).
- `apps/bot/tests/drivers.rs`: recording and replaying through the public command line.

## Out of scope

- `ReplayTransport`, `VirtualClock` and the divergence report themselves (M3-020); the digest function
  and `cargo xtask lints` (M3-021).
- `--connections N --stagger-ms` and the `load_step` scenario, which is the M9 step-up load test
  (M9-003).
- The `vehicle_roundtrip` scenario (M4, once vehicles are replicated).
- Any game-side behaviour: the bot replays traffic, it does not replay physics.

## Acceptance criteria

- `sixm-bot --record out.sixmrec --scenario walk --duration 60s --server <addr>` writes a capture whose
  header validates with M3-014's reader and whose summary reports bytes written and records dropped.
- `sixm-bot --replay out.sixmrec` exits 0 with zero divergences on the unchanged pipeline, prints the
  digest path, and produces the same digest on a second run (observability tests rows 16-18).
- `sixm-bot --replay` against a mutated recording: a bumped `protocol_version` exits 4 with the refusal
  message of §7.6; a truncated file exits non-zero for a regression replay and is accepted with a warning
  for a load replay.
- `sixm-bot --scenario join_leave --server <addr>` shows a leave and a rejoin inside the 30 s window
  reattaching the same player, and a rejoin outside the window creating a new session; both are asserted
  from the bot summary and the server log line.
- The new flags appear in `--help` with the units documented, and an unknown flag exits non-zero with
  the usage line.
- `cargo test -p sixm-bot` and `cargo xtask layering` pass; the bot still holds no game logic (rule 6).

## Notes / references

- The `apps/bot` module names disagree between
  [networking.md §1](../networking.md#1-crates-and-modules) (`record.rs`) and
  [observability.md §P1](../observability.md#p1-crates-and-modules) (`capture.rs`, `replay.rs`). This
  issue follows observability.md; the plan owner should delete the other naming.
- `join_leave` in M3 exercises sessions, not entities: no remote ped spawns until M4-007, so the
  scenario's success criterion is the session and the `PlayerJoined`/`PlayerLeft` control messages.
- Exit codes are part of the interface because CI reads them; they belong in the crate doc's *Entry
  points*, not only in the help text.
