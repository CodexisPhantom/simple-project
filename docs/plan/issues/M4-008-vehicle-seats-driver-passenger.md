# Entering and leaving vehicles as driver and passenger

- Milestone: M4 — Sync v1 = MVP
- Labels: owner/dev-a, area/client, area/sync, type/feature
- Size: M
- Depends on: M2-013, M4-003, M4-007, M4-016
- Budget: B1 (<= 1 ms CPU added to the game thread)

## Context

D1 exercises two players sharing one car and a third parked nearby, and vehicles are where ownership
hand-over is hardest: game physics run on the owner's client, so a driver change is an ownership change,
while a passenger is not — the driver keeps simulating the car and every observer derives the passenger's
transform from the vehicle plus a seat offset
([§7.2](../networking.md#72-assignment-and-transfer-seats)). A seat therefore costs one occupancy record
and no per-tick ped record, which is why the seat model is worth building before any UI.

This is the client half of the seat exchange plus the build-data seat offsets; the grant rules and the
take-back live in [M4-003](M4-003-ownership-transfer-take-back.md), and the natives
(`SET_PED_INTO_VEHICLE` with `-1` for the driver seat) come from M2-013. The vehicles themselves are
created server-side from config ([M4-016](M4-016-server-entity-creation-and-spawned-message.md),
[networking.md §7.6](../networking.md#76-entity-creation-server-authoritative-spawn)): no client
message creates the car this issue puts players into, and v1 client creation stays default-deny.

Work-order coverage: [networking.md](../networking.md#5-work-order) row 20.

## Scope

- `crates/core/client/src/ownership.rs`: `SeatRequest` / `SeatRelease` sending, `SeatGranted` /
  `SeatDenied` / `OwnershipRevoked` handling, and switching one entity between *simulated by me* and
  *display only*.
- Driver hand-over: on `SeatGranted` the client starts simulating and uploading the vehicle at 30 Hz and
  attaches its ped; on `OwnershipRevoked` the previous owner stops simulating and switches that vehicle
  to interpolated display.
- Passenger attach: stop sending ped transforms, send `movement` and `flags` only, and let the game's own
  attach place the local ped.
- Seat offsets from the `[seats]` block of the 1.0.2.1 build data file, read through
  `crates/adapters/gta6/src/build_data.rs`
  ([game-adapter.md §7.2](../game-adapter.md#72-schema)).
- Leaving: `SeatRelease` returns the ped to its own client; a driver's release makes the vehicle `Free`
  and the server parks it.
- Denial feedback and the 1 s timeout, with a late grant still honoured
  ([§4 flows](../networking.md#4-flows) "Enter a vehicle as driver" item 6).

## Out of scope

- The server's grant rules, distance check, lease and take-back:
  [M4-003](M4-003-ownership-transfer-take-back.md).
- The enter and leave natives and the put-in-vehicle placement: M2-013,
  `crates/adapters/gta6/src/entity.rs`.
- Occupancy encoding on the wire: [M4-001](M4-001-ped-vehicle-snapshot-encoding.md) writes the record,
  [M4-005](M4-005-interest-management-v1.md) decides who receives it.
- Any in-car UI, prompt or interaction menu: M7.

## Acceptance criteria

- `cargo test -p sixm-client driver_handover` covers the full exchange: request sent, grant received,
  the client simulating and uploading, and on `OwnershipRevoked` the vehicle switching to display-only
  with the server's corrected transform applied once.
- `cargo test -p sixm-client passenger_attach` shows the passenger sends no ped transform after the
  grant, still sends `movement` and `flags`, and follows the vehicle through the seat offset.
- `cargo test -p sixm-client seat_denials` maps each `SeatDenied` reason (`TooFar`, `Occupied`,
  `WrongBucket`, `NoDriver`) to the game's own "cannot enter" feedback and keeps the ped free.
  A request sent while the vehicle is `Transferring` is denied `Occupied` and never queued
  ([§7.2](../networking.md#72-assignment-and-transfer-seats) as settled); the client may retry.
- `cargo test -p sixm-client seat_timeout` shows the attempt abandoned after 1 s with the prompt hidden,
  and a grant arriving after the timeout still honoured because the ped is still in range.
- `cargo test -p sixm-client seat_offsets` reads the four seat offsets from build data and derives a
  passenger transform matching the server's derivation within 1 cm.
- In-game check, described in the pull request: two clients, one drives, the second enters as passenger,
  then a swap (passenger becomes driver after a stop) and a driver exit. Recorded logs from both clients
  show the observer's in-vehicle position error inside the D1 2 m threshold (checked by
  [M4-009](M4-009-position-log-wiring.md)'s comparison, run in [M4-012](M4-012-d1-exit-test-and-recorded-run.md)).
- `sixm-bot --scenario vehicle_roundtrip` (owned by [M4-010](M4-010-bot-recording-and-replay.md)) drives,
  takes a passenger, drops it and re-enters — the scripted proof that the seat state machine survives
  repetition without leaking an occupancy row.
- No new hot path outside the frame: cost is inside
  `crates/core/client/benches/client_frame_80_entities.rs::client_frame_80_entities` <= 1 ms: B1.

## Notes / references

- [ADR-0006](../decisions/0006-netcode-authority.md): the server decides ownership; the client predicts
  nothing and keeps walking while it waits, so no rollback exists to test.
- Nothing on the wire carries a seat *offset*: it is a game fact and lives in build data
  (layering rule 2, [architecture.md](../architecture.md#layering-rules)).
- Resolved: a request arriving during a transfer is denied `Occupied`, never queued
  ([§7.2](../networking.md#72-assignment-and-transfer-seats)); asserted in M4-003's `driver_grant` and
  this issue's `seat_denials`. The door-distance check uses the server's last accepted ped position,
  not a client-claimed one, so a spammy or lying requester gains nothing (§7.2, §2.4 rate bucket).
- A passenger cannot own a vehicle, so a vehicle whose driver is silent denies the passenger seat with
  `NoDriver` rather than leaving the car unowned
  ([§4 flows](../networking.md#4-flows) "Enter a vehicle as passenger" item 5).
