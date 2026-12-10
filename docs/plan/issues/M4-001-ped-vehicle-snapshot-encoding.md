# Ped and vehicle snapshot encoding with quantization

- Milestone: M4 — Sync v1 = MVP
- Labels: owner/dev-b, area/sync, area/proto, type/feature
- Size: M
- Depends on: M3-002, M3-007, M3-016, M4-013
- Budget: B5 (<= 16.6 ms CPU per tick), B6 (938 B per saturated snapshot, 20 070 B/s per client), B8 (0 allocations per tick in steady state)

## Context

M3 landed the bit writer and the codecs ([networking.md](../networking.md#51-primitives), work-order
row 2) and the bit-level ped and vehicle record encode/decode with its benches (row 6: `PedState`,
`VehicleState`, `Seat`, `Occupancy` in `crates/core/proto/src/state.rs`, bench budget
`encode_ped_record` <= 100 ns). What M4 adds is the *server-side snapshot*: for one client, a header
plus records read out of `sixm-world`'s columns, written with the mask-driven field selection of
[§5.3 and §5.4](../networking.md#53-ped-record), addressed through that client's own handle table
([§5.3, `handle`](../networking.md#53-ped-record)), and split across datagrams that respect
`TARGET_DATAGRAM_PAYLOAD` ([§2.2](../networking.md#22-datagram-payload-budget)).

Two numbers make this issue testable and connect it to the MVP: a D1 snapshot is 132 B and a
saturated one is 938 B, i.e. two datagrams ([§10](../networking.md#10-bandwidth-per-client)), and the
three quantization terms of [§5.5](../networking.md#55-quantization-against-the-d1-thresholds) spend
5 % of the D1 error budget and leave the rest to the game side. The handle table has 4 096 slots per
client ([§5.3](../networking.md#53-ped-record)), far above the interest N of
[§8](../networking.md#8-interest-management-r4), so a lower entity limit never changes the wire.

Work-order coverage: this is the record half of [networking.md](../networking.md#5-work-order) row 16; [M4-002](M4-002-delta-compression-acked-baselines.md) is the baseline half.

## Scope

- `crates/core/proto/src/handle.rs`: `EntityHandle` (12-bit index + 4-bit generation) and the
  per-client handle table: allocate, resolve, bump the generation on reuse, and remove an entry on
  `EntityExit` so a stale handle can never address a different entity ([§6](../networking.md#6-delta-compression-against-acked-baselines) item 6).
- `crates/core/sync/src/snapshot.rs`: `SnapshotHeader`, `SnapshotBuilder::begin`, record assembly from
  `World` columns through the codecs, the datagram striping loop (a record that does not fit
  `free_bits()` starts the next datagram), `SnapshotStats`.
- `crates/core/sync/src/lib.rs`: re-exports for the new public surface.
- `crates/core/sync/src/config.rs`: the encoder-relevant settings (records per datagram, N from build
  data, target payload).
- Mapping functions from the world columns of [§3](../networking.md#3-data) to `PedState` and
  `VehicleState`, with the movement enum of §5.3 and the flags of §5.3-§5.4.
- Tests asserting the byte counts of §10.1 and the quantization error of §5.5.

## Out of scope

- Delta compression, the baseline ring and ack handling: [M4-002](M4-002-delta-compression-acked-baselines.md).
- Which entities go into the snapshot: [M4-005](M4-005-interest-management-v1.md).
- The decoder side inside the client (interpolation and the entity driver): [M4-006](M4-006-interpolation-remote-entity-driver.md).
- The columns themselves and the grid: [M4-013](M4-013-world-columns-and-grid.md).
- Change the wire layout: §5 is fixed for protocol `0.1`; a layout change is a protocol bump
  ([§11](../networking.md#11-protocol-version-and-compatibility)).

## Acceptance criteria

- `cargo test -p sixm-sync snapshot_size_d1` writes a snapshot for the D1 shape (7 moving peds, 3
  moving vehicles, one header) and asserts exactly 132 B, matching
  [§10.2](../networking.md#102-the-d1-case-8-players-2-real--6-bots).
- `cargo test -p sixm-sync snapshot_size_saturated` asserts 938 B for 64 peds and 16 vehicles
  [§10.3](../networking.md#103-64-and-128-players) and that it is emitted as exactly two datagrams
  with `TARGET_DATAGRAM_PAYLOAD = 640`, each carrying the same header and the same baseline.
- `cargo test -p sixm-sync record_bits` asserts the per-field bit widths of §5.3 and §5.4 (ped 83
  bits moving, 24 bits idle; vehicle 132 bits; occupancy 68 bits) against the encoder output, so a
  codec edit that changes the wire fails here.
- `cargo test -p sixm-proto handle_table` covers: generation bump on reuse, a stale handle resolving
  to `None`, `EntityExit` removing the entry, and the table never exceeding the per-build entity limit.
- `cargo test -p sixm-sync quantization_error` asserts the three-axis quantization term (ped 6.8 mm,
  vehicle 27 mm) and the step values 7.8125 mm, 31.25 mm and 1 cm of
  [§5.5](../networking.md#55-quantization-against-the-d1-thresholds).
- `crates/core/sync/benches/snapshot_build_128.rs::snapshot_build_128` <= 1.5 ms per tick, with 128 clients
  x 80 records (about 100 ns per record, the derivation in
  [§10.3](../networking.md#103-64-and-128-players)): B5.
- `cargo test -p sixm-sync --release no_alloc` with the counting allocator reports 0 allocations
  across 100 ticks of snapshot building once the per-client scratch buffers exist: B8.
- A decoder round trip of a hand-built golden datagram reproduces the input states, and a truncated
  datagram is rejected rather than partially applied.

## Notes / references

- [ADR-0006](../decisions/0006-netcode-authority.md) (the server sends state, the owner sends
  updates), [ADR-0016](../decisions/0016-base-stack.md) (hand-written wire, `bitcode` only for control
  messages), [ADR-0015](../decisions/0015-performance-budgets.md) (B5, B6, B8).
- Open question 9 of [networking.md](../networking.md#open-questions): how often a 4-bit handle
  generation wraps in a busy session. This issue makes the churn measurable (a counter on the table);
  the answer here decides between more handle bits and forced full-state resends.
- Open question 11: the absolute-position codec assumes a map inside +/-41 943 m. The world bounds
  come from game data in M2; until then a value outside the range is an error, never a silent wrap.
- Record the ordering with [M4-013](M4-013-world-columns-and-grid.md): the encoder reads the columns
  that issue adds, so its mapping test uses a `World` built by the store tests.
- The snapshot record carries no model (by design, §5.4): the model arrives once on `EntitySpawned`
  ([M4-016](M4-016-server-entity-creation-and-spawned-message.md), §7.6), so this encoder never reads
  or writes the `model` column added to the §3 Data table.
- Per-build entity limits (R4, spike 5 = M1-005) affect the interest N of
  [M4-005](M4-005-interest-management-v1.md), not this encoder: a lower N makes the snapshot smaller and
  changes nothing on the wire.
