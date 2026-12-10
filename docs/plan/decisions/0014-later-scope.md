# ADR-0014: Later scope

## Status
Accepted

## Context
Several features are wanted but would delay v1. Source: `docs/bootstrap/00-context.md` D14.

## Decision
Not in v1: custom content streaming, voice chat, anti-cheat, a FiveM API compatibility shim,
Discord and Steam login, the wasmtime host with more languages, a native PC build adapter,
splitting one world across several processes. Also not in v1: L9 combat sync (weapons, damage,
death), L10 HTTP from scripts behind an `http.request` capability with an operator allowlist,
L11 multi-instance central services (if decided Later; a deployment scale-out of
`sixm-services`, not a split of one world across processes), and
L12 object/prop replication. Each gets a placeholder milestone with no issues
([milestones.md](../milestones.md)). The architecture leaves room: WIT API (wasmtime), host
profiles and build data (PC build), id-based world state (multi-process), `sixm-net` interface.

## Consequences
- Reviews reject v1 work that closes these doors.

## Alternatives rejected
- Any of these in v1: each is a milestone of work on its own.
