# ADR-0018: Scripting developer experience

## Status
Accepted

## Context
Source: `docs/bootstrap/00-context.md` D18.

## Decision
Better than FiveM while staying close to it: (1) LuaLS stubs generated from WIT; (2) typed net
events declared with a schema in the manifest, validated by the server; (3) hot reload in
developer mode; (4) errors with `resource:file:line` and a Lua stack trace on both sides, in the
server console and an in-game dev console; (5) a per-resource profiler (CPU per tick, memory,
event counts) on server and client, exportable; (6) a DAP debugger in developer mode; (7) headless
resource tests through `sixm-bot`; (8) a `sixm` CLI to scaffold, run a dev server, lint, pack and sign.

## Consequences
- Items 6 and 7 may move after M6 ([milestones.md](../milestones.md)).

## Alternatives rejected
- FiveM parity only: no reason for developers to switch.
