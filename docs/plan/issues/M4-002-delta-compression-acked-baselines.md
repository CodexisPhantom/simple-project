# Delta compression against acked baselines

- Milestone: M4 — Sync v1 = MVP
- Labels: owner/dev-b, area/sync, type/feature
- Size: M
- Depends on: M4-001, M3-001, M3-002
- Budget: B5 (<= 16.6 ms CPU per tick), B6 (3950 B/s downstream per client at the D1 shape), B8 (0 allocations per tick in steady state)

## Context

A snapshot that names a baseline the client acknowledged costs a mask change per entity instead of the
full record: an idle ped is 24 bits, and a moving ped is written against the previous acknowledged
position offset ([§5.3](../networking.md#53-ped-record),
[§6](../networking.md#6-delta-compression-against-acked-baselines)). This is the issue that makes the
O(N) bandwidth claim of [§10.3](../networking.md#103-64-and-128-players) true, and it is the reason the
server carries 61 KB of baseline history per client, the dominant server RAM cost of the design.

The ack arrives for free in the `StateUpdate` header's one-byte `ack_bits`
([§5.2](../networking.md#52-datagram-headers)), so no new message class is introduced.

Work-order coverage: this is the baseline and delta half of [networking.md](../networking.md#5-work-order) row 16.

## Scope

- `crates/core/sync/src/baseline.rs`: `BaselineRing` with 32 snapshots (1.6 s at 20 Hz) of per-entity
  state, `push`, `ack` (an `AckWindow` from M3-001's `StateUpdate`), `baseline`, `newest_acked`, and
  eviction that keeps memory bounded.
- `crates/core/sync/src/delta.rs`: `write_record` for one entity against a baseline entry, deciding
  full versus delta, and choosing the absolute position form when `base` is `None`, the offset would
  exceed +/-16 m (ped) or +/-256 m (vehicle), or the record does not fit the remaining datagram space
  ([§6](../networking.md#6-delta-compression-against-acked-baselines) item 4).
- `crates/core/sync/src/snapshot.rs`: `baseline_seq` in the header, the full-snapshot recovery path
  when no ack is inside the ring, and `EntityExit` removing the entity from the ring.
- `crates/core/sync/src/config.rs`: ring depth, baseline window and the rebase rule.
- A test-visible counter of full versus delta records per snapshot for the D1 bandwidth check.

## Out of scope

- The record codecs and the handle table: [M4-001](M4-001-ped-vehicle-snapshot-encoding.md).
- Per-client bandwidth ceiling enforcement and the M9 step-up curve: M9-002, M9-003.
- Retransmission or repair packets. A lost snapshot is replaced 50 ms later
  ([§6](../networking.md#6-delta-compression-against-acked-baselines) last paragraph).
- Client-side application of a delta onto the interpolation buffer: [M4-006](M4-006-interpolation-remote-entity-driver.md).

## Acceptance criteria

- `cargo test -p sixm-sync baseline_ring` covers ring eviction at 32 entries, `newest_acked` choosing
  the newest acked sequence still in the ring, and the ring's memory staying at 32 x 80 x 24 B
  ~= 61 KB per client ([§3](../networking.md#3-data)).
- `cargo test -p sixm-sync full_resend_when_stale` shows that with no ack for 1.6 s every record is
  written in full, and that no record is ever encoded against a baseline older than the ring.
- `cargo test -p sixm-sync no_state_older_than_window` replays a synthetic 1 % loss ack pattern and
  asserts no client state older than 1.6 s is referenced
  ([§6 tests row 16](../networking.md#6-tests)).
- `cargo test -p sixm-sync idle_ped_24_bits` asserts an unchanged ped costs 24 bits and its record
  carries an empty field mask, matching [§10.1](../networking.md#101-per-message-sizes).
- `cargo test -p sixm-sync d1_bandwidth` asserts the D1 snapshot stays at 132 B and 3950 B/s
  downstream per client over 20 ticks: B6.
- `crates/core/sync/benches/snapshot_build_128.rs::snapshot_build_128` <= 1.5 ms per tick with the baseline
  lookup in the loop, 128 clients: B5.
- `cargo test -p sixm-sync --release no_alloc` reports 0 allocations per tick across 100 ticks: B8.
- `EntityExit` removes the entity from the ring, so a later snapshot cannot name a stale baseline entry
  for it (unit test).

## Notes / references

- [ADR-0006](../decisions/0006-netcode-authority.md), [ADR-0015](../decisions/0015-performance-budgets.md),
  [ADR-0016](../decisions/0016-base-stack.md) (snapshots unreliable, so no retransmission logic).
- The serial-number window is sufficient by construction: 16 bits at 20 Hz is 54 minutes against a
  1.6 s ring ([§5.2](../networking.md#52-datagram-headers)); this issue is where that claim gets a test.
- Shaped after Quake 3 and Source snapshot deltas ([§6](../networking.md#6-delta-compression-against-acked-baselines)).
- Open question, for M9 not this issue: the ring depth (32 here) is the knob if server RAM per client
  matters more than recovery speed.
