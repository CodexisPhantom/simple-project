# Bandwidth budget per client: accounting and ceiling enforcement

- Milestone: M9 — Scale
- Labels: owner/dev-b, area/sync, area/observability, type/feature, status/provisional
- Size: S
- Depends on: M4-001, M4-002, M0-008
- Budget: B5 (<= 16.6 ms CPU per tick), B6 (bandwidth per client, [../networking.md#10-bandwidth-per-client](../networking.md#10-bandwidth-per-client))

## Context

[../networking.md#10-bandwidth-per-client](../networking.md#10-bandwidth-per-client) derives a per-client
budget with arithmetic shown in place: 3 950 B/s for the D1 case, 20 070 B/s (≈ 160 kbit/s) for a
saturated interest set at 64 and 128 players. Those rows are marked "initial, tune in M9", and the whole
calculation assumes every ped and vehicle in range moves on every snapshot, no scripting traffic, and all
clients at full interest. Nothing in the server enforces any of it: the snapshot builder emits what the
interest set contains and the transport sends it.

M9 is where B6 stops being a table and becomes code. Work-order row 23 of
[../networking.md#5-work-order](../networking.md#5-work-order) asks for `sixm-sync::budget` with
per-client accounting, ceiling enforcement and metrics; the module exists in the plan's tree
([../networking.md#1-crates-and-modules](../networking.md#1-crates-and-modules)) and nothing else
specifies what "enforcement" means when a client genuinely has more entities in range than fit.

## Scope

- `crates/core/sync/src/budget.rs`: `BandwidthBudget` per session with a rolling one-second window of
  bytes sent, a ceiling from `SyncConfig`, and the degradation decision for one snapshot.
- Enforcement follows the order of the levers in §10.3, per client rather than globally: drop the most
  distant records first, then skip a snapshot for that client, never truncate a record and never send a
  partial datagram.
- Wire the accounting into `crates/core/sync/src/snapshot.rs` (record selection) and read the sent-bytes
  counter from `crates/core/net/src/datagram.rs` so the number is what left the socket, not an estimate.
  The window is updated per tick, from counters, with no per-packet allocation (B8).
- Metrics: extend [../observability.md#53-server-counters](../observability.md#53-server-counters) with
  the per-client budget counters this needs (`sixm_server_client_budget_bytes_per_s` and a dropped-records
  counter), because a metric name is an API.
- Tune `TARGET_DATAGRAM_PAYLOAD` in [../networking.md#22-datagram-payload-budget](../networking.md#22-datagram-payload-budget)
  against the measured 128-player snapshot size, and recompute §10.3 if enforcement changes the average
  case.
- The scripting share of the budget: report, per step of the M9-003 run, what fraction of B6 the standard
  5-resource set consumes, so the row in
  [../scripting.md#7-spike-dependencies](../scripting.md#7-spike-dependencies) that says "if the per-client
  budget cannot hold 128 kbit/s of events" gets an answer.

## Out of scope

- Picking a different ceiling. B6 is B6; this issue measures whether the derived ceiling holds and
  reports the levers, it does not renegotiate the budget.
- Changing snapshot or echo rates: 20 Hz and 30 Hz are §4, and the "drop to 15 Hz" lever is only executed
  if the M9 curve makes it necessary, in M9-006 or a follow-up.
- Protocol changes: a control message telling the client it is being rate limited is not needed, because
  the client already tolerates any interest set (it drops entities it has not seen in 60 snapshots).
- Client-side accounting: `sixm_client_net_rx_bytes_per_s` already exists.

## Acceptance criteria

- `cargo test -p sixm-sync --test budget` passes three cases it names: a client under the ceiling is
  unaffected, a client over it loses its most distant records, and a record is never split across a
  budget cut.
- A snapshot that had records dropped still decodes: the striping test decodes the emitted datagrams with
  `sixm-proto`'s decoder and gets exactly the records the budget kept, no decode error.
- Accounting does not cost a tick: the budget pass is measured inside the `snapshot_build_128` bench in
  `crates/core/sync/benches/`, which stays <= 1.5 ms per tick, and the tick it runs in stays under B5 in
  the M9-003 run.
- Zero allocations: the counting-allocator run of M9-011 reports 0 allocations for the snapshot and budget
  path over 10 000 ticks.
- At 128 sessions the run reports no client above its B6 ceiling for 30 consecutive seconds while
  `sixm_server_tick_us` p99 stays under 16.6 ms, with the per-client figures in `summary.json` (M9-003)
  and the ceiling it applied in the run header.
- [../observability.md#53-server-counters](../observability.md#53-server-counters) lists every counter
  this issue adds, and `metrics json` on the dev server shows them once the run is going.

## Notes / references

- Spikes that can change this issue: none. B6 is payload accounting inside `sixm-sync`; M1-006 can only
  change which transport carries the payload (relay or direct QUIC), and the payload ceiling is unchanged
  by that hop. The transport question is M9-010.
- Open question, for the owner: [../networking.md#6-tests](../networking.md#6-tests) row 23 lists no bench
  for the budget pass. Either the `snapshot_build_128` bench absorbs it (preferred: the pass is part of
  building a snapshot, and one number is easier to gate) or a new `budget_account_128` bench is added and
  §6 gains a row. The first option is what the acceptance criteria assume.
- Open question: whether a client that is persistently over its ceiling should be told. A server that
  silently sends less to a client standing in a crowd shows that client more popping than its neighbours.
  Deferred: the interest set already bounds the records, so over-ceiling should be rare, and the M9 run
  says how rare.
- The levers in [../networking.md#103-64-and-128-players](../networking.md#103-64-and-128-players) are
  global (lower `n_ped`, 15 Hz, 11-bit offsets); per-client enforcement is not in that list and must not
  become a quiet fourth lever without a review note.
- Related: ADR-0015 for the budget-is-a-requirement rule, ADR-0016 for "no allocation in hot loops".
