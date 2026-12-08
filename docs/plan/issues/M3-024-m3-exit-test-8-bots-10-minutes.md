# M3 exit test: 8 bots for 10 minutes at 100 ms RTT

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-bot, area/sixm-server, type/test
- Size: S
- Depends on: M3-004, M3-005, M3-006, M3-007, M3-008, M3-009, M3-010, M3-011, M3-016
- Budget: B5 (<= 16.6 ms CPU per tick), B6 (per-client bytes as in networking.md §10)

## Context

The milestone exists to be provable, and this is the proof
([milestones.md](../milestones.md)): 8 `sixm-bot`s connect to `sixm-server` in developer-mode auth,
exchange reliable messages and datagrams for 10 minutes at 100 ms RTT, a 9th is rejected by the
developer-mode cap, and a client with a different protocol version is rejected with a clear message.

Each half of that sentence is owned by another issue; this issue is the run that holds them together
and the numbers that come out of it. Ten minutes is not arbitrary: it is past the point where a 16-bit
sequence window wraps in any meaningful sense, past the 30 s session retention window, and past the
first reconnect, so a leak in a queue, a bucket or a baseline ring shows up as growth rather than as a
guess.

## Scope

- The run procedure, written down where the next person finds it: bots launched with
  `--scenario walk --rtt-ms 100 --loss 0.01 --seed <n> --record`, one bot started with a bumped
  `PROTOCOL` to produce the mismatch, one extra bot to hit the cap.
- A single command that runs the whole thing and exits non-zero on any failed assertion (a shell
  script or an `xtask` verb — see Notes: the plan names neither).
- The evidence bundle: the server's 10 s log lines with `sixm_server_tick_us` and the overrun counter,
  each bot's summary, per-client bytes sent and received, and the position logs.
- A short results table in the pull request or issue comment: tick p50/p99/max, per-client bandwidth
  against [networking.md §10.2](../networking.md#102-the-d1-case-8-players-2-real--6-bots), zero
  crashed processes, the two rejection messages verbatim.

## Out of scope

- Position-error thresholds and the owner-versus-observer comparison: D1's 0.5 m and 2 m are M4's exit
  test (M4-012), because no remote entity moves before M4.
- Interest management, delta compression and ownership: M4.
- The step-up load test and the published scaling curve: M9.
- A CI job for this run: ten minutes plus two network conditions is a manual run at this stage; wiring
  it into CI is M4's decision once the D1 harness exists.

## Acceptance criteria

- 8 bots stay connected in developer mode for 10 minutes at 100 ms RTT and 1 % loss with no
  disconnection, no server restart and no panic in any process; the run exits 0 and its summary lists
  8 admitted sessions with their durations.
- The 9th bot is refused: its output contains the capacity rejection with `Reject` code `0x11` and
  `CONNECTION_CLOSE 0x11`, and the server log carries one `warn` line naming the peer and the limit.
- A bot built with a bumped `PROTOCOL` is refused with the two-version message of
  [networking.md §11](../networking.md#11-protocol-version-and-compatibility), verbatim, and the
  server logs both version pairs at `warn`; the other 8 sessions are unaffected.
- Reliable and unreliable traffic both flow for the whole run: the bot summaries show `TimeSync` at
  1 Hz on the control stream and a continuous datagram count, with zero writes dropped by a full
  outbound queue after the first 30 s.
- B5 holds throughout: the 10 s log lines report `sixm_server_tick_us` p99 at or below 16.6 ms and
  `tick_overruns_total` at zero at the end of the run.
- B6 holds: per-client downstream and upstream bytes per second, measured from the run's own counters,
  are at or below the 8-player arithmetic of
  [networking.md §10.2](../networking.md#102-the-d1-case-8-players-2-real--6-bots) plus 20 %, with the
  measured value and the difference recorded in the results table.
- Server RSS and per-bot RSS are flat over the run: the last five minutes' samples are within the first
  five minutes' plus 10 %, which is the cheapest evidence that no queue, bucket or ring leaks.

## Notes / references

- Open question for the plan owner: where the run command lives. The plan names `cargo xtask exit-test`
  for the D1 comparison (M4) and nothing for this run; candidates are a `cargo xtask` verb, a script
  under a `scripts/` directory that no document mentions, or a `sixm-bot` subcommand (rejected by
  observability.md §6.4 for the exit test on the grounds that repo tooling belongs in `xtask`, and this
  run is repo tooling too). This issue assumes an `xtask` verb; the reviewer confirms.
- The 20 % allowance on B6 is stated rather than hidden: the arithmetic in §10 assumes every entity in
  range moves on every snapshot, and a real run does not. If the measured value exceeds it, the
  finding belongs in M9's tuning list, not in a quiet acceptance criterion.
- This issue is deliberately the last of M3: it is the only place the four milestone-exit sentences are
  asserted together, and if it fails, the failure names which of its dependencies is wrong.
