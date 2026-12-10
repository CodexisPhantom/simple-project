# ADR-0031: Server-authoritative entity creation; replicated objects Later

## Status
Accepted

## Context
The wire had seat and ownership messages but no way for a non-player entity (a vehicle to drive, a
parked car) to come into existence in the server world, and no rule for whether script-spawned
entities replicate. Source: D1 in `docs/bootstrap/00-context.md`;
[networking.md §7.6](../networking.md#76-entity-creation-server-authoritative-spawn).

## Decision
- The server is the only creator of replicated entities: it allocates the `EntityId`, validates the
  model against build data and caps, and announces each entity to a client with `EntitySpawned`
  when it enters that client's interest set. Sources are server config, later server scripts, and a
  client request message that is default-deny in v1 (`allow_client_create = false`).
- Replication rule: entities created by server-side scripts (and by server config) replicate as
  server-owned entities; entities created by client-side scripts are local-only and never replicate.
  There is no promotion path from a local entity to a replicated one.
- Replicated objects/props are Later (L12 in [ADR-0014](0014-later-scope.md)):
  v1 has no object wire record and no object spawn in the sync layer.

## Consequences
- The D1 vehicles are seeded by server config ([M4-016](../issues/M4-016-server-entity-creation-and-spawned-message.md)),
  not created by any client.
- Server scripts in v1 create frozen server-owned peds/vehicles; moving a scripted ped needs a
  server update path designed in M6 (networking open question 16).
- Client scripts keep FiveM-shaped `CreatePed`/`CreateVehicle` as local calls; authors must not
  expect them to be visible to other players.

## Alternatives rejected
- Client-created entities adopted by the server on first update: the server would inherit an
  unvalidated model, transform and owner from an untrusted client.
- Broadcasting every creation to all clients regardless of interest: wastes the spawn budget on
  entities a client will never see (R4).
- Object replication in v1: a third record shape and spawn path for a feature D1 does not need.
