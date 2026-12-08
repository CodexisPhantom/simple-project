# ADR-0008: Own accounts only in v1

## Status
Accepted

## Context
Servers need a stable player identity. Source: `docs/bootstrap/00-context.md` D8.

## Decision
v1 identity is own accounts: email + password, argon2id hashes, short-lived signed session
tokens. Discord and Steam login are Later. SixM hosts the central services: auth, master list,
server browser, license keys.

## Consequences
- See [services.md](../services.md). Dev auth mode (no services) exists from M3 for local testing.

## Alternatives rejected
- Discord/Steam only: external dependency for the core path, platform terms risk.
- Rockstar/Social Club identity: touches the official online service (R5).
