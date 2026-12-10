# Heartbeat load test

- Milestone: M8 — Central services
- Labels: owner/dev-b, area/sixm-central, area/services, type/test, status/provisional
- Size: M
- Depends on: M3-008, M8-006
- Budget: none

## Context

D15 is silent on the services, so [services.md §6](../services.md#6-master-list-and-heartbeat) defines
the one budget this document owns: 2 000 servers at a 30-second interval for 30 minutes — 120 000
heartbeats, 66.7/s — with p99 handler latency under 50 ms, no `5xx`, flat memory, database CPU under
25 %, and nothing marked stale by the sweeper. A second run at 20 000 servers (667/s) records the
ceiling for the M9 capacity note. The arithmetic in §6.2 is a derivation; this issue replaces it with
measurements.

It is a `type/test` issue: the deliverable is a repeatable run and the numbers it prints, not a feature.

## Scope

- `crates/core/central/tests/loadtest.rs`: the driver, `#[ignore]` by default, that seeds N virtual
  servers (certificate, listing row, identity key), then drives signed heartbeats at the documented
  interval through the router with a real database, and reports p50/p99/max handler latency, request
  count, `5xx` count, RSS sampled once a minute, database writes/s and CPU.
- `crates/core/central/tests/loadtest.rs`: the browse half — 500 simulated browsers at 2/min against
  `GET /v1/servers`, p99 under 100 ms (services.md §6 row 14's load column).
- `crates/core/central/tests/loadtest.rs`: the 20 000-server configuration, one run, results recorded
  rather than asserted.
- `../services.md` §6: a "measured" paragraph under the tests table with the date, the hardware, the two
  runs and the pass/fail per criterion, so the next reader does not re-derive §6.2's arithmetic.
- `crates/core/telemetry/src/metrics.rs` usage: register the handler-latency histogram and the
  heartbeat counter through the registry rather than printing them ad hoc, so the run and the live
  service report the same names.

## Out of scope

- Any production endpoint or feature. If a run shows a bottleneck, the fix is its own bug issue.
- The `sixm-bot --fake-servers N` mode that
  [services.md §6](../services.md#6-master-list-and-heartbeat) asks for: no module in
  `apps/bot/src/` owns it (the tree lists `run.rs`, `scenario.rs`, `replay.rs`, `capture.rs`,
  `report.rs`), it is dev-a's crate, and an in-process driver through the router measures what this
  issue needs. See Notes.
- Multi-instance behaviour, sharding and the shared rate-limit store: Later
  ([ADR-0035](../decisions/0035-single-instance-services-v1.md)); this issue's 20,000-server run is
  the measurement M9-012 checks its triggers against. Browse CPU at 20,000 listings is in scope
  here only as the recorded second run, because ADR-0035 names browse p99 as a trigger.
- TLS, ACME and the network stack: the run is through the router, so a TCP/rustls bottleneck would be
  invisible here and is out of scope by design.

## Acceptance criteria

- `cargo test -p sixm-central --test loadtest -- --ignored --nocapture` runs the 2 000-server, 30-minute
  configuration and prints a single summary block: requests, p50/p99/max latency, `5xx` count, RSS per
  minute, database writes/s, database CPU.
- The run passes all five criteria of
  [services.md §6](../services.md#6-master-list-and-heartbeat): p99 handler latency < 50 ms, zero `5xx`,
  RSS within 10 % of the start value at the end, database CPU < 25 %, and
  `listing::tests`-visible `last_heartbeat_at` staleness count of zero at the end.
- The 20 000-server run completes and its numbers are written into
  [services.md §6](../services.md#6-master-list-and-heartbeat) as the recorded ceiling, with the
  statement of what breaks first.
- The browse run (500 clients at 2/min) reports p99 < 100 ms against 2 000 seeded listings.
- The summary block is machine-readable: the test writes `target/loadtest-<unix>.json` next to the print,
  so two runs can be compared without a person copying numbers.
- The test is skipped in normal CI (`#[ignore]`) and runs in a nightly job or by hand; the pull request
  shows one complete run's printed summary and the recorded paragraph.
- `cargo clippy --workspace --all-targets -- -D warnings` green.

## Notes / references

- Spikes that can change this issue: none
  ([services.md §7](../services.md#7-spike-dependencies)).
- Open question, needs the bot owner (dev-a): services.md asks for `sixm-bot --fake-servers N` "so the
  load test needs no real game servers". No bot module owns HTTP load, and the bot's crate links a fake
  game (M3-008) it would not use here. Either the plan gives `apps/bot/src/` a load module or the line
  in services.md is corrected to point at this test. Until then this issue uses the in-process driver.
- What the in-process driver cannot see: TLS handshakes, HTTP/2 framing, connection churn. §6.2's 69
  GB/month ingress figure includes framing; the run measures handler cost only. Stated here so the
  numbers are not over-read.
- The heartbeat body cap (512 B) and the eight-tag worst case (about 320 B) are fixed by M8-006; the
  driver sends the eight-tag shape, because that is the expensive one.
- Related: [services.md §6](../services.md#6-master-list-and-heartbeat),
  [performance.md](../performance.md) (which carries no services row — this is why the budget is defined
  in services.md), [observability.md §5](../observability.md#5-metrics-and-counters) (histogram names).
