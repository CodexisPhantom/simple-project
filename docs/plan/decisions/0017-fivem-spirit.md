# ADR-0017: Keep FiveM concepts and names

## Status
Accepted

## Context
The target audience is FiveM developers. Source: `docs/bootstrap/00-context.md` D17.

## Decision
v1 supports: resources that start, stop and restart (`ensure`, `restart`); `resource.toml`
mirroring `fxmanifest.lua` fields; net events (`RegisterNetEvent`, `TriggerServerEvent`,
`TriggerClientEvent`, `AddEventHandler`); exports; commands; state bags; routing buckets; convars
and `server.cfg`; coroutine threads with `Wait` (`CreateThread`); a server console. SixM differs
only for safety or developer experience; each difference is listed in [scripting.md](../scripting.md).
Client game access goes through a typed game-agnostic API; raw natives are a declared capability.

## Consequences
- The WIT API names follow FiveM where possible.

## Alternatives rejected
- A new API design: loses the audience's existing knowledge.
- Exact FiveM API clone in v1: the compatibility shim is Later ([ADR-0014](0014-later-scope.md)).
