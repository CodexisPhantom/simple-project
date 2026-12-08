# `ReplayTransport`, `VirtualClock` and the divergence report

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-net, area/sixm-telemetry, type/feature
- Size: M
- Depends on: M3-014, M3-003, M0-007
- Budget: none

## Context

Replay is what turns a capture into a test: the same recorded session, fed through the same pipeline
twice, must produce the same world state, and any difference must name the first tick and entity where
it appeared ([observability.md §7.5](../observability.md#75-replay-and-determinism)). Two pieces make
that possible and neither exists yet: a transport that delivers recorded inbound records instead of
socket traffic, and a clock that only the driver advances, so nothing in the pipeline reads wall time.

`ReplayTransport` implements the same `Transport` trait as the quinn transport, so the code under test
does not know it is being replayed. Outbound records produced by the pipeline are compared against the
recorded ones: a mismatch is a **divergence report, not a failure of the replay** — a replay still
returns a result, because an intentional behaviour change is exactly what a divergence should reveal.

## Scope

- `crates/core/net/src/record/replay.rs`: `ReplayTransport` (inbound records delivered in file order,
  each stamped with the record's tick and monotonic time; outbound records consumed by comparison), and
  the divergence report type — first differing tick, record kind, byte offset, both payloads' lengths.
- `crates/core/telemetry/src/clock.rs`: the `VirtualClock` implementation of `Clock` advanced only by
  the driver, plus the injection point (a `Clock` passed into everything that reads time below the
  apps).
- `crates/core/net/tests/replay.rs`: record, replay, compare.
- The replay outcome type the bot driver reports on (M3-022 owns the driver, not the outcome).

## Out of scope

- The record file format, writer and reader (M3-014).
- The determinism digest and `cargo xtask lints` (M3-021).
- The `sixm-bot --replay` command line (M3-022).
- Client-side replay through `sixm-client-core`: that crate lands in M4, and the plumbing named in
  observability work order row 16 ("through client-core") is due then.
- Determinism of the game itself: a replay never runs natives.

## Acceptance criteria

- Integration `crates/core/net/tests/replay.rs`: a 60 s two-bot session is recorded against a local
  server; replaying the client-side capture delivers exactly the recorded inbound records, in order,
  with their recorded ticks, and the outbound comparison reports zero divergences when the pipeline is
  unchanged (observability tests rows 16-18).
- Replaying the same file twice produces the same divergence report and the same digest, byte for byte.
- A deliberately changed outbound encoder (one bit flipped in a test build) produces a divergence
  report naming the first differing tick, the record kind and the byte offset, and the replay completes
  rather than aborting.
- `VirtualClock` is the only time source on the replay path: a test that advances the clock by hand sees
  the pipeline's timestamps move by exactly that amount, and a replay with a frozen clock produces
  identical output over ten runs.
- A recording whose `protocol_version` differs is refused before any record is read, with the message
  and exit code 4 of
  [observability.md §7.6](../observability.md#76-version-policy-and-failure-cases); a truncated file
  is refused for a regression replay.
- `cargo test -p sixm-net -p sixm-telemetry` and `cargo xtask layering` pass, with `sixm-telemetry`
  reachable from `sixm-net` (it sits below `sixm-common` per
  [ADR-0025](../decisions/0025-telemetry-crate.md)).

## Notes / references

- The order of the three prohibitions in
  [observability.md §7.5](../observability.md#75-replay-and-determinism) matters to this issue: no wall
  clock below the app, no unordered iteration in state a snapshot depends on, no RNG on the replay path.
  The first is this issue's; the second is a review rule for `sixm-world` (M3-007) and `sixm-sync`
  (M4); the third has no seeded generator in M3 and becomes relevant when M4 adds one.
- The `Clock` injection must not become an argument threaded through every function: it is constructed
  once per process (app) and read through the telemetry crate, which is why `cargo xtask lints` can
  enforce "no `Instant::now` in `crates/`".
- `sixm-net` depending on `sixm-telemetry` is a new edge. It is allowed because telemetry sits below
  `sixm-common` (ADR-0025) and the alternative — a clock type in `sixm-common` — contradicts that ADR's
  charter argument. Confirm with the layering check rather than by argument.
