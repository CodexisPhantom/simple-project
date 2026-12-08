# `sixm-proto`: ped and vehicle records, update and echo codecs

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-proto, type/feature
- Size: M
- Depends on: M3-001, M3-002, M3-015, M0-004
- Budget: B5 (<= 16.6 ms CPU per tick), B6 (per-client bytes as in networking.md §10), B8 (0 allocations per tick in steady state)

## Context

This is the datagram the whole product sends: a `Snapshot` at 20 Hz, an `Echo` at 30 Hz and a
`StateUpdate` at 30 Hz, each a quantized bit-packed record list behind a fixed header
([networking.md §2.1](../networking.md#21-what-goes-where),
[§5.2](../networking.md#52-datagram-headers)). The M3 exit needs these three to exist and to be
measurably cheap before M4 puts delta compression and interest management on top of them; without the
codecs there is nothing to exchange but pings.

The numbers are all derived, not chosen. A moving ped record is 83 bits (10.4 B), a vehicle 132 bits
(16.5 B), so the 8-player D1 case is 3 950 B/s downstream and 1 434 B/s upstream per client
([networking.md §10](../networking.md#10-bandwidth-per-client)). The encode cost is bounded by the tick
budget: 128 clients x 80 records x 20 Hz is 205 k records/s, so 100 ns per record is about 2 % of a
core. A record is only written when a field differs from the client's acked baseline — an idle ped
costs 24 bits — which is why the mask exists even though baselines themselves arrive in M4.

## Scope

- `crates/core/proto/src/state.rs`: `PedState`, `VehicleState`, `Seat`, `Occupancy` — the plain values
  the codecs encode, with no game or snapshot knowledge.
- `crates/core/proto/src/snapshot.rs`: `SnapshotHeader`, `SnapshotEncoder`, `SnapshotDecoder` (kind 3,
  tick, `seq`, `baseline_seq`, `record_count`), the record mask and the field order of
  [networking.md §5.3](../networking.md#53-ped-record)-[§5.4](../networking.md#54-vehicle-record).
- `crates/core/proto/src/update.rs`: `StateUpdateHeader` (tick, `ack_snapshot_seq`, the 8-bit
  `ack_bits` window, the 92-bit `InputFrame`, `record_count`), `InputFrame`, `AckWindow`, encoder and
  decoder.
- `crates/core/proto/src/echo.rs`: `EchoHeader` (tick, `ack_snapshot_seq`, `ack_input_seq`,
  `record_count`) and its encoder and decoder — 12 B minimum even when nothing changed.
- `crates/core/proto/benches/record.rs`: the three criterion benchmarks.
- `crates/core/proto/tests/records.rs`: the bit-exact size table and the golden datagram.

## Out of scope

- Choosing which records a client receives and encoding them against an acked baseline
  (`sixm-sync::interest`, `baseline`, `delta`, `snapshot`): M4-002, M4-005.
- Building the per-client datagram stream and striping at `TARGET_DATAGRAM_PAYLOAD`
  (`sixm-sync::snapshot::SnapshotBuilder`): M4.
- Validation of an incoming `StateUpdate` (speed, teleport, state changes): M4-004.
- Echo reconciliation on the client and the interpolation buffer: M4.
- Compression of any kind: the wire is already bit-packed and compression is not in the plan.

## Acceptance criteria

- Bit-exact size test: a moving ped record encodes to 83 bits and a moving vehicle record to 132 bits,
  an idle ped with no changed field to 24 bits, and the absolute-position ped form to 116 bits; a test
  asserts each against
  [networking.md §5.3](../networking.md#53-ped-record)-[§5.4](../networking.md#54-vehicle-record)
  (networking tests row 6).
- Golden datagram: a hand-built byte string in the test decodes to the documented
  `PedState`/`VehicleState`, and re-encoding it reproduces the same bytes, so a field order or bit
  width change cannot pass silently.
- Header sizes: `Snapshot` header 80 bits, `StateUpdate` 160 bits, `Echo` 80 bits, and the `InputFrame`
  is 92 bits with the 1/512 axis and 1/2048 camera scales.
- `cargo bench -p sixm-proto --bench record` reports `encode_ped_record` at or below 100 ns,
  `encode_vehicle_record` at or below 150 ns and `decode_record` at or below 60 ns. Derivations: 205 k
  records/s at 128 players makes 100 ns about 2 % of a core; a client decodes 80 records inside its
  1 ms frame, so 60 ns is 5 % of B1. The M0-004 gate fails CI on a regression over 10 percent.
- A counting-allocator test asserts encode and decode allocate nothing when writing into a
  caller-provided buffer (B8).
- `AckWindow` handles the wrap at 16 bits: a test acks sequence 65 535 and then 0 and reads back the
  right set.
- Encoded sizes are consistent with
  [networking.md §10.1](../networking.md#101-per-message-sizes) within 1 byte per record on the D1 case,
  asserted by a test that builds the 8-player snapshot and measures it (B6).

## Notes / references

- [milestones.md](../milestones.md) puts "ped and vehicle snapshot encoding with quantization" in M4
  (M4-001), while [networking.md](../networking.md) work order row 6 tags the same work M3. This issue
  takes the row: the M3 exit cannot exchange datagrams without the codecs, and the codecs have no
  dependency on M4's sync logic. M4-001 should be narrowed to the snapshot assembly that consumes
  these codecs — reported to the plan owner.
- The mask bits are a wire contract: adding a field means a version bump, not an extra bit in the
  reserved slot.
- `Occupancy` carries up to four 16-bit occupant handles and is written only when it changes, which is
  where a seat change becomes cheap; seat *state machines* are M4-008.
- Open question 11 of [networking.md](../networking.md#open-questions) (is ±41.9 km at 1 cm enough for
  the map) is answered by M2's world-bounds measurement; if not, the absolute position costs one more
  bit per axis and B6 rises with it.
