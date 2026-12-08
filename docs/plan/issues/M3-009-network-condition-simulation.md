# Network condition simulation (latency, loss)

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-net, area/sixm-bot, type/feature
- Size: S
- Depends on: M3-003, M3-008
- Budget: none

## Context

Every milestone from here is measured at 100 ms RTT with loss: the M3 exit run (8 bots, 10 minutes),
D1's 30 minutes at 100 ms RTT with 1 % loss ([ADR-0001](../decisions/0001-mvp-scope.md),
[milestones.md](../milestones.md)), the snapshot-loss scenarios of
[networking.md §6](../networking.md#6-delta-compression-against-acked-baselines), and the M9 load
test. None of that can run on a LAN without a way to impose delay and loss, and no document gives one:
[networking.md](../networking.md) open question 6 expects "M4 with a simulated link" but the plan has
no module for it.

A wrapping `Transport` is the only shape that works here: it sits at the same seam as `quic.rs`, so it
delays exactly what the real transport would deliver and nothing above it knows. An OS-level shaper
(`tc netem`, Windows traffic control) is a second option, but it is not reproducible on a developer
machine and cannot be used in CI.

## Scope

- A wrapper implementing `sixm-net`'s `Transport` trait (`crates/core/net/src/transport.rs`, M3-003)
  that applies one-way delay and loss in both directions, with a seeded generator and a per-direction
  configuration (delay, jitter, loss rate, duplicate rate).
- One-way delay is scheduled through `sixm_telemetry::clock::Clock` (`VirtualClock` under test,
  `SystemClock` in a run) so a test is deterministic and `cargo xtask lints` stays green
  ([observability.md §7.5](../observability.md#75-replay-and-determinism)).
- `apps/bot/src/scenario.rs`: the knob that turns the wrapper on for a bot run — `--rtt-ms 100`,
  `--loss 0.01`, `--seed`, applied to the bot's connection only.
- The intended M3 exit configuration as a named preset: 100 ms RTT means 50 ms each way, 1 % loss,
  seed recorded in the run's summary.
- Integration test covering 1 000 datagrams under the preset.

## Out of scope

- Server-side shaping: the delay is imposed by the participant under test, not by `sixm-server`, so a
  server tick measurement is never distorted by the harness.
- Reordering, MTU black holes, bandwidth caps and cellular-style burst loss: add them when a
  measurement asks for one.
- The D1 exit-test harness and its log diff (M4-012); this issue only supplies the link.
- OS-level shapers as a CI dependency.

## Acceptance criteria

- Unit test: with loss 0 and delay 50 ms each way, 1 000 datagrams arrive in order, none dropped, and
  the arrival timestamps under `VirtualClock` are exactly 100 ms apart from send.
- Unit test: with loss 0.01 and a fixed seed, the drop count over 100 000 datagrams is 1 000 ± 100 and
  the same seed reproduces the same drop set; a different seed produces a different set.
- Integration: the bot's run summary records the applied RTT, loss rate and seed, and two runs with
  the same seed produce identical summaries except for the wall-clock fields.
- `cargo xtask lints` passes: no `Instant::now`, `SystemTime::now` or `SystemTime::elapsed` on the
  delayed path.
- The wrapper adds no measurable cost to the unwrapped case: with delay 0 and loss 0, the M3 exit run's
  tick p99 is within 5 % of a run without the wrapper.
- The fake transport is accepted wherever `Transport` is accepted, proven by the same integration test
  running against the real loopback `quinn` transport and against the wrapper.

## Notes / references

- Open question for the plan owner, needed before implementation starts: the module path. No module
  tree in the plan has a slot for this (the closest is `crates/core/net/src/relay.rs`, which is the
  loopback relay for M1-006's failure case, a different thing). Candidates: `crates/core/net/src/sim.rs`
  behind a `sim` feature, or test-support code under `crates/core/net/tests/`. The first is preferred,
  because `sixm-bot` needs it in a non-test build. An ADR is not required for either.
- Determinism matters more than realism here: an unreproducible 100 ms RTT is not evidence. The seed is
  recorded next to the numbers it produced.
- Related: [networking.md §9](../networking.md#9-interpolation-on-the-observer) derives the 100 ms
  interpolation buffer from this link; if the preset changes, that budget's derivation changes with it.
