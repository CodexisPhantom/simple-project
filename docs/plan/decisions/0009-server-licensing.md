# ADR-0009: Developer mode cap and license keys

## Status
Accepted

## Context
SixM is GPL ([ADR-0004](0004-license.md)); any cap in the binary can be removed by a fork.
Source: `docs/bootstrap/00-context.md` D9.

## Decision
Without an official license key, a server runs with at most 8 players (developer mode), with or
without the central services (LAN/offline). Real enforcement lives in the services: only licensed
servers appear on the master list and can validate central-account session tokens.

## Consequences
- A fork can run uncapped, unlisted, and without central accounts. This is documented in [services.md](../services.md).

## Alternatives rejected
- Obfuscated or signed-binary enforcement: incompatible with GPL freedoms and defeated by forks.
