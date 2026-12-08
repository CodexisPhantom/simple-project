# Client-side counters: tick cost, RAM, bandwidth, entities

- Milestone: M4 — Sync v1 = MVP
- Labels: owner/dev-a, area/client, area/telemetry, type/feature
- Size: S
- Depends on: M0-008, M4-006, M4-007
- Budget: B1 (frame cost p99 <= 1000 µs), B3 (<= 150 MB extra RAM without UI)

## Context

B1 and B3 are requirements, and the D1 exit test is where they are read
([performance.md](../performance.md#how-each-budget-is-measured)). M0-008 built the registry, the
histograms and the log-line export; M0-007 and M0-010 gave `sixm-telemetry` its `Role`, its paths and its
clock. What is missing for M4 is the sync and net part of the client counter set of
[observability.md §5.2](../observability.md#52-client-counters-sampled-or-recorded-on-the-game-thread):
how many remote entities exist, how many are drawn, how many bytes a snapshot is, what the link carries,
and what the process costs in private bytes.

The host-side brackets (`sixm_client_frame_cost_us`, `sixm_client_tick_cost_us`,
`sixm_client_present_cost_us`) come from `sixm-host`'s `FrameCost` (observability work-order row 9,
completed in M2); this issue makes sure the whole set reaches one metrics line at the cadence the D1 run
needs.

## Scope

- `crates/core/client/src/frame.rs`: record `sixm_client_entities_remote` and
  `sixm_client_entities_drawn` per frame, and drain the net-side samples.
- `crates/core/client/src/session.rs`: `sixm_client_net_rx_bytes_per_s`, `sixm_client_net_tx_bytes_per_s`,
  and the `sixm_client_snapshot_bytes` histogram sample taken on the receive path.
- `crates/adapters/host/src/metrics.rs`: the off-thread RAM sampler for `sixm_client_ram_private_mb` every
  5 s, and the metrics line cadence from `SIXM_METRICS_INTERVAL_MS` (set to 10 000 for the D1 run, which
  is the window [performance.md](../performance.md#how-each-budget-is-measured) B1 calls "logged every
  10 s").
- `apps/bot/src/report.rs`: the same counters in `metrics.jsonl` and `summary.json` so the six bots report
  like the two clients.
- A check that no counter introduced here samples on the game thread where a counter is enough.

## Out of scope

- The registry, the bucket sets and the export writers: M0-008.
- `sixm_client_spawn_pins_in_flight`, `sixm_client_spawn_pins_leaked_total` and
  `sixm_client_spawn_latency_ms`, which are written by `sixm-gta6` (M2-012) and only read here.
- `sixm_client_script_cpu_us` (M6), `sixm_client_overlay_cost_us` (M7), CEF RAM (B4, M7).
- The server counters, which are M3-010's and M4-004's.
- Deciding the verdict against B1 and B3: that is [M4-012](M4-012-d1-exit-test-and-recorded-run.md).

## Acceptance criteria

- Every counter of [observability.md §5.2](../observability.md#52-client-counters-sampled-or-recorded-on-the-game-thread)
  that this milestone can produce appears once per interval in one `event="metrics"` line of the client
  log, and the field names match the registry names exactly (a test asserts the name list, because a name
  is an API).
- `cargo test -p sixm-client entities_bounded` shows `sixm_client_entities_remote` never exceeding the
  interest N with a saturated world, tying the counter to [M4-005](M4-005-interest-management-v1.md).
- `cargo test -p sixm-client snapshot_bytes_histogram` shows a D1 snapshot sampling at 132 B and a
  saturated one at 938 B, so the histogram is the bandwidth instrument of
  [networking.md §10](../networking.md#10-bandwidth-per-client).
- A 10-minute `sixm-bot` run produces `metrics.jsonl` (one object per interval) and a final `summary.json`
  with counts, p50/p99 per histogram and peak RAM
  ([observability.md §5.4](../observability.md#54-export) item 4).
- The RAM gauge is taken on its own thread: a test with a counting fake clock shows the sampler running at
  the 5 s cadence and outside the frame brackets.
- `crates/core/telemetry/benches/metrics_record.rs` budgets hold unchanged (counter `add` <= 20 ns,
  histogram `record` <= 40 ns) with the new counters registered.
- Two clients of the D1 run log `sixm_client_frame_cost_us` and `sixm_client_ram_private_mb` at the 10 s
  window, which is what [M4-012](M4-012-d1-exit-test-and-recorded-run.md) asserts as B1 and B3 held.

## Notes / references

- [ADR-0015](../decisions/0015-performance-budgets.md), [ADR-0025](../decisions/0025-telemetry-crate.md).
- Size S because the registry, the histogram machinery and the export exist from M0; the work is wiring
  and the name stability check.
- The bandwidth numbers on the client are compared against
  [networking.md §10.2](../networking.md#102-the-d1-case-8-players-2-real--6-bots) and, if M3's measurement
  disagrees, that section's arithmetic is restated (P7 row "M3 measurement").
- B3's number only becomes real in [M4-012](M4-012-d1-exit-test-and-recorded-run.md) (delta against the
  same layer without SixM); this issue makes it visible, it does not set it.
