# Ownership assignment, transfer and take-back

- Milestone: M4 — Sync v1 = MVP
- Labels: owner/dev-b, area/sync, area/security, type/feature
- Size: M
- Depends on: M3-001, M3-007, M4-013
- Budget: B5 (<= 16.6 ms CPU per tick), B8 (0 allocations per tick in steady state)

## Context

[ADR-0006](../decisions/0006-netcode-authority.md) is the whole design in one sentence: the server
decides who owns an entity, the owner simulates it, the server validates and can take it back. A
client owns its own ped for the ped's life; a vehicle is owned by its driver while driven and by the
server when it sits parked ([§7.1](../networking.md#71-state)). Entering a car, leaving it, a silent
owner and a disconnect are all ownership transitions, so they land here rather than in the client
issues: the client asks, this table decides.

This issue also carries security work-order row 11 (`sixm-sync::ownership`: request, distance, lease,
capability, deterministic hand-over) and the take-back half of
[security.md §5.2](../security.md#52-ownership-and-movement-validation). The violation *decision* is
[M4-004](M4-004-server-validation.md); the freeze and the revocation message are here.

Work-order coverage: this is the ownership half of [networking.md](../networking.md#5-work-order) row 14.

## Scope

- `crates/core/sync/src/ownership.rs`: `Owner`, `Ownership` (`Free`, `Held`, `Transferring`,
  `Frozen`), `OwnershipTable` with `owner`, `state`, `claim`, `release`, `freeze`, `tick`, returning
  `Grant`, `Denial`, `Released`, `Takeback`.
- Seat requests on the server side: the `SeatRequest` / `SeatRelease` handlers producing `SeatGranted`
  and `SeatDenied` ([§7.2](../networking.md#72-assignment-and-transfer-seats)), including the 3 m
  door distance, the same-bucket rule, and the rule that a passenger never changes the vehicle's owner.
- Silence and lease: an owner silent for 15 ticks loses the entity to a freeze, then to
  `Held(Server)` ([§7.2](../networking.md#72-assignment-and-transfer-seats),
  [§7.4](../networking.md#74-take-back)).
- Take-back: freeze for 60 ticks with `wronged: true`, one reliable `OwnershipRevoked` to the offender,
  offer-back only after three consecutive agreeing updates
  ([§7.4](../networking.md#74-take-back)).
- Disconnect and rejoin on the ownership side: peds owned by the session become `EntityExit` plus a
  despawn, driven vehicles become `Held(Server)` and frozen with occupancy cleared, the session record
  is kept 30 s, and the ped row is freed with a generation bump after it
  ([§7.5](../networking.md#75-disconnect)).
- `crates/core/world/src/player.rs` session binding and stored position used by the rejoin path.
- `crates/core/sync/src/config.rs`: lease ticks, freeze ticks, door radius, hand-over thresholds.

## Out of scope

- Speed, teleport and state-change checks and their counters: [M4-004](M4-004-server-validation.md).
- The client half of the seat exchange (request, feedback, attach): [M4-008](M4-008-vehicle-seats-driver-passenger.md).
- Capability checks on seat requests: `sixm-security::capability` is M6 (work order step 12), so v1
  grants seats without a capability argument. See Notes.
- Routing buckets as a real second world: M6. v1 keeps every entity and player in bucket 0.

## Acceptance criteria

- `cargo test -p sixm-sync claim_race` runs two claims for the same ped in one tick and exactly one
  wins, with the same result whatever the input order, satisfying the done-when of
  [security.md](../security.md#5-work-order) row 11.
- `cargo test -p sixm-sync driver_grant` covers the four grant conditions of
  [§7.2](../networking.md#72-assignment-and-transfer-seats): exists, is `Free`/`Held(Server)` or its
  owner is silent, ped within 3 m of a door, same bucket. Each failure yields the matching `SeatDenied`
  reason (`TooFar`, `Occupied`, `WrongBucket`, `NoDriver`).
- `cargo test -p sixm-sync passenger_keeps_owner` shows a `FrontRight` grant leaves the vehicle's owner
  unchanged and marks the ped `attached_to = vehicle` with `seat = FrontRight`.
- `cargo test -p sixm-sync silence_and_freeze` shows a 15-tick silence freezing the entity and a
  60-tick freeze ending in `Held(Server)`, with one `OwnershipRevoked` emitted exactly once for the
  offender and none for observers.
- `cargo test -p sixm-sync disconnect_rejoin` covers: ped gone to observers, driven vehicle frozen with
  occupancy cleared, rejoin inside 30 s reattaching to the stored position, and a rejoin after 30 s
  getting a new ped (the 20-cycle bot run lives in [M4-010](M4-010-bot-recording-and-replay.md)).
- Take-back is reliable and ordered: an `OwnershipRevoked` is queued on the control stream once per
  revocation and never dropped when the offender's snapshot stream is lossy (unit test with a lossy
  datagram sink and a reliable sink).
- `cargo test -p sixm-sync --release no_alloc` reports 0 allocations per tick for the ownership pass and
  the seat handlers: B8.
- The ownership pass runs inside the server tick, so its cost is proved by the tick histogram
  `sixm_server_tick_us` p99 <= 20 000 µs over the D1 run
  ([observability.md §5.3](../observability.md#53-server-counters)): B5. No criterion bench is added
  here because [networking.md](../networking.md#6-tests) names none for this module; see Notes.
- The rejoin window is configurable and set to 30 s (initial,
  [§7.5](../networking.md#75-disconnect)); a changed value is config-only.

## Notes / references

- Seat offsets are build data, not SixM facts (layering rule 2): `[seats]` in
  `data/builds/<build-id>.toml` read by `crates/adapters/gta6/src/build_data.rs`
  ([game-adapter.md §7.2](../game-adapter.md#72-schema)).
- Client-side prediction is deliberately absent: the client sends `SeatRequest` and keeps walking while
  it waits ([§4 flows](../networking.md#4-flows)), so no rollback exists to test.
- Contradiction to settle with the security owner:
  [security.md](../security.md#5-work-order) row 11 names a capability check in the ownership path,
  while `sixm-security::capability` and the generated capability enum are M6 (row 12). This issue
  ships the distance, lease and bucket checks and leaves the capability argument for M6; record the
  decision in the issue before starting.
- Open question: does a `Transferring` state need a timeout shorter than the 15-tick silence rule, or
  does the silence rule cover a lost `SeatGranted`? The plan lists both states without saying which
  wins ([§7.1](../networking.md#71-state)).
- Gap in the plan, recorded rather than invented: [networking.md](../networking.md#6-tests) lists no
  criterion bench for `sixm-sync::ownership`, although the pass is inside the 30 Hz tick. If the tick
  histogram shows the ownership pass as a cost, this issue adds
  `crates/core/sync/benches/ownership.rs` and the plan's test table gains the row.
