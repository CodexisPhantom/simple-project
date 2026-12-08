# ADR-0006: Own netcode with server-assigned ownership

## Status
Accepted

## Context
Game physics only run on clients. The game's online code must not be touched (R5).
Source: `docs/bootstrap/00-context.md` D6, R4, R5.

## Decision
SixM has its own sync on top of game natives. The server decides who owns each entity; the owner
simulates it; the server validates every update (speed, teleport, state changes) and can take
ownership back. No fixed player number: the goal is the most players per process the hardware
allows, measured and published in M9. v1 is one process.

## Consequences
- See [networking.md](../networking.md) and [performance.md](../performance.md).
- Splitting one world across processes is Later ([ADR-0014](0014-later-scope.md)); `sixm-world` keeps state behind ids so it can be partitioned.

## Alternatives rejected
- Server-side physics: the server has no game engine.
- Peer-to-peer: no authority, no validation.
- Reuse the game's online stack: legal risk (R5) and unknown internals.
