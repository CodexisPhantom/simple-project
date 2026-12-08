# Netcode recording and replay in `sixm-bot`

- Milestone: M4 — Sync v1 = MVP
- Labels: owner/dev-b, area/bot, type/feature
- Size: S
- Depends on: M3-008, M3-014, M4-007, M4-008
- Budget: none

## Context

A 30-minute D1 run cannot be debugged by repeating it. The recording format and the replay transport came
in M3-014 ([observability.md §7](../observability.md#7-netcode-record-and-replay)); M4 is where they earn
their keep: the D1 session is captured, a divergence is replayed offline, and the M9 load test later reuses
the same recordings inverted as synthetic load. The bot is the vehicle for both because it is the only
client with no game attached.

This issue also delivers the scripted scenarios D1 needs — the six bots must walk, drive, ride as
passengers and rejoin on cue, and the two real clients follow the same script by hand.

Work-order coverage: the recording and replay toolkit for
[networking.md](../networking.md#5-work-order) row 22, plus the M4 scenarios that the bot drivers of
[observability.md](../observability.md#p5-work-order) row 18 replay.

## Scope

- `apps/bot/src/scenario.rs`: the M4 scenarios — `walk`, `vehicle_roundtrip` (drive, pick up a passenger,
  drop it, re-enter), `join_leave` (20 rejoin cycles), and `d1` (the six-bot half of the exit test with a
  100 ms RTT / 1 % loss simulated link from M3-009).
- `apps/bot/src/capture.rs`: `--record` wiring for a scenario run, on the client capture role and on the
  server capture role for a bot-to-server session.
- `apps/bot/src/replay.rs`: `--replay` driver over `ReplayTransport` and `VirtualClock`, the state digest
  every 30 ticks, and exit codes 3 and 4 for a format or protocol mismatch.
- `apps/bot/src/report.rs`: `metrics.jsonl` and `summary.json`, including `inexact=true` when the recording
  had dropped or truncated records, and the position-log teardown hook
  ([M4-009](M4-009-position-log-wiring.md)).

## Out of scope

- The record format, the writer ring, the reader and `ReplayTransport` themselves: M3-014 and
  `crates/core/net/src/record*`.
- The deterministic clock injection and `cargo xtask lints`: M3-014's step 17.
- The step-up load test and the published scaling curve: M9-003, M9-006.
- The comparison maths and the verdict: [M4-009](M4-009-position-log-wiring.md) and
  [M4-014](M4-014-xtask-exit-test-cli.md).

## Acceptance criteria

- `cargo run -p sixm-bot -- --scenario join_leave` runs 20 rejoin cycles against a dev server and
  `summary.json` reports a join and a leave latency per cycle, with `inexact` false when nothing was
  dropped.
- `cargo run -p sixm-bot -- --scenario vehicle_roundtrip` drives, takes a passenger, drops it and
  re-enters; the run ends without a leaked occupancy row or a leaked spawn pin.
- `cargo run -p sixm-bot -- --scenario d1 --bots 6` starts six bots with the simulated 100 ms RTT and 1 %
  loss link and holds them for the duration, which is the bot half of
  [M4-012](M4-012-d1-exit-test-and-recorded-run.md).
- Record and replay: a 60 s two-bot session recorded with `--record` replays twice with identical state
  digests; a replay whose header protocol version is mutated exits 4 with the message of
  [§7.6](../observability.md#76-version-policy-and-failure-cases); a truncated capture is refused for a
  regression replay and accepted for a load replay with `inexact=true`.
- The M4 desync harness works: a recording of a session with a reported rubber-band replays offline and
  the divergence report names the first differing tick and entity.
- Capture sizes match the arithmetic of [§7.3](../observability.md#73-size-estimate) within 20 % over a
  5-minute run.
- `cargo xtask lints` stays green: no wall-clock read below the apps on the replay path.

## Notes / references

- [observability.md §7](../observability.md#7-netcode-record-and-replay) owns recording and replay. M3-014
  landed the format, the writer, the reader and `ReplayTransport`; this issue wires the M4 scenarios and
  the regression harness, i.e. the toolkit [networking.md](../networking.md#5-work-order) row 22 assumes.
- Open question, recorded: which capture is the canonical artefact for a D1 regression — the client
  capture (replay drives the client pipeline) or the server capture (recorded input drives the server
  pipeline, but is refused across game builds per
  [§7.6](../observability.md#76-version-policy-and-failure-cases)). Store both for the exit test and pick
  one afterwards.
- Open question 10 of [networking.md](../networking.md#open-questions): does the 30 Hz echo help
  reconciliation, or does 20 Hz feel the same? The replay harness plus the rubber-band measurement here is
  where that answer comes from.
