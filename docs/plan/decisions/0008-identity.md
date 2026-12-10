# ADR-0008: Own accounts only in v1

## Status
Accepted

## Context
Servers need a stable player identity. Source: `docs/bootstrap/00-context.md` D8.

## Decision
v1 identity is own accounts: email + password, argon2id hashes, short-lived signed session
tokens (15-minute access, 30-day rotating refresh with reuse detection). Discord and Steam login
are Later. SixM hosts the central services: auth, master list, server browser, license keys —
running as a single instance in v1 ([ADR-0035](0035-single-instance-services-v1.md)). Email is the
only recovery factor in v1; password reset is single-use, 30-minute, and revokes every session
([security.md](../security.md) §9.1). No shared/global ban list exists: bans are per-server operator
state ([ADR-0034](0034-per-server-bans.md)); the services only disable accounts for abuse of the
services themselves.

## Consequences
- See [services.md](../services.md). Dev auth mode (no services) exists from M3 for local testing.

## Alternatives rejected
- Discord/Steam only: external dependency for the core path, platform terms risk.
- Rockstar/Social Club identity: touches the official online service (R5).
