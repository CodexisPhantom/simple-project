# Server-authoritative entity creation and the EntitySpawned message

- Milestone: M4 — Sync v1 = MVP
- Labels: owner/dev-b, area/sync, area/world, area/security, type/feature
- Size: M
- Depends on: M3-001, M3-007, M4-005, M4-013
- Budget: B5 (<= 16.6 ms CPU per tick), B8 (0 allocations per tick in steady state), B6 (spawn messages inside the §10 control allowance)

## Context

The wire had seats and ownership but no way to create a vehicle (or any non-player entity) in the
server world, while the D1 test needs two players sharing a car plus a parked car
([networking.md §10.2](../networking.md#102-the-d1-case-8-players-2-real--6-bots)). The design is
[§7.6](../networking.md#76-entity-creation-server-authoritative-spawn) and
[ADR-0031](../decisions/0031-server-authoritative-entity-creation.md): the server alone creates
replicated entities, from config now and from server scripts in M6; client creation requests exist
on the wire but are default-deny in v1.

## Scope

- `crates/core/world/src/store.rs` / `entity.rs`: the `model` column (§3 Data) and
  `World::spawn(kind, model, pos, heading, bucket) -> Result<EntityId, SpawnError>` with the hard
  world cap 2 048 (M4-013 owns the columns; this issue owns the creation policy above them).
- `crates/core/sync/src/` creation policy: the §7.6 bounds table (per-bucket vehicle/server-ped caps,
  model allowlist = build-data `[models]` names intersected with the operator list, position bounds,
  kind set), checked before allocation; `[[spawn]]` server-config parsing at startup (the D1 seed:
  the shared car and the parked car); `allow_client_create` handling with `EntityCreateDenied`.
- `crates/core/sync/src/interest.rs` (with M4-005): `InterestDiff` entry emits
  `EntitySpawned { entity, kind, model }` on the control stream before the first snapshot record;
  despawn and interest exit emit `EntityExit`; server despawn path (config removal/console) frees the
  row with a generation bump.
- Counters: `sixm_server_entity_create_denied_total{reason}`, `sixm_server_entities_spawned_total`
  (registered in [observability.md §5.3](../observability.md#53-server-counters)).

## Out of scope

- Client-side `EntitySpawned` handling and model validation: [M4-007](M4-007-join-leave-spawn-despawn.md).
- Script-driven creation: M6 owns the server-script host call; this issue's internal creation entry
  point is what that call will use ([networking.md §7.7](../networking.md#77-replication-rule-for-script-spawned-entities)).
- Replicated objects/props: Later ([ADR-0031](../decisions/0031-server-authoritative-entity-creation.md)).
- Enabling client creation: the flag stays `false` in v1; the denied path is the tested path.

## Acceptance criteria

- `cargo test -p sixm-sync create_caps` fills a bucket to 256 vehicles and 128 server peds and
  asserts the next spawn of each kind is `CapReached` with no allocation and the counter incremented;
  the world hard cap refuses past 2 048 regardless of bucket settings.
- `cargo test -p sixm-sync create_allowlist` covers: model outside build data denied
  (`ModelNotAllowed`), model in build data but outside a restrictive operator list denied, kind
  `object` denied, out-of-bounds position denied. Each denial allocates nothing and replies to the
  requester only.
- `cargo test -p sixm-sync client_create_default_deny`: with `allow_client_create = false` (the v1
  default) every `EntityCreateRequest` draws `EntityCreateDenied { Disabled }` and no entity exists;
  with the flag on in a test config, a valid request spawns `Free`/`Held(Server)` (creation grants no
  ownership) inside its rate bucket, and a second request inside the bucket window is `RateLimited`.
- Integration: a dev server started with the D1 seed config has the shared car and parked car in the
  world before any client connects; a bot joining sees `EntitySpawned` for each in-range vehicle
  before its first vehicle record, and the model column value on the wire matches build data.
- `cargo test -p sixm-sync --release no_alloc` reports 0 allocations per tick for the creation and
  interest-entry/despawn pass in steady state: B8.

## Notes / references

- [ADR-0031](../decisions/0031-server-authoritative-entity-creation.md);
  [networking.md §7.6](../networking.md#76-entity-creation-server-authoritative-spawn) owns the bounds
  table and the flow ("Server spawns a vehicle").
- The client-request rate bucket (1/s, burst 2) is shared with the §2.4 control buckets implemented
  in [M4-018](M4-018-netcode-abuse-limits.md); either issue landing first takes the bucket, the other
  consumes it.
- Server scripts creating entities is M6 design work (networking open question 16 covers moving a
  scripted ped after spawn); the report to the scripting owner is recorded in the plan-fix report.
