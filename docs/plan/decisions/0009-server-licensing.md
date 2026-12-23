# ADR-0009: Developer mode cap and license keys

## Status
Replaced by [ADR-0041](0041-open-servers.md): there are no license keys and no cap.

## Context
The code of SixM is public ([ADR-0040](0040-noncommercial-license.md)); any cap in the binary can be removed by a fork.
Source: `docs/bootstrap/00-context.md` D9.

## Decision
Without an official license key, a server runs with at most 8 players (developer mode), with or
without the central services (LAN/offline). Real enforcement lives in the services: only licensed
servers appear on the master list and can validate central-account session tokens.

## Consequences
- A fork can run uncapped, unlisted, and without central accounts. This is documented in [services.md](../services.md).
- License revocation acts in three speeds: ticket minting and browser visibility stop at once; the
  server's own delist-and-fallback lands at its next heartbeat (services.md §5). Player bans are a
  separate, per-server mechanism ([ADR-0034](0034-per-server-bans.md)), not license state.

## Alternatives rejected
- Obfuscated or signed-binary enforcement: defeated by whoever builds the public code.
