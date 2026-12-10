# ADR-0007: Secure by design, client never trusted

## Status
Accepted

## Context
Clients run on players' machines; servers run third-party resources. Source:
`docs/bootstrap/00-context.md` D7, R9.

## Decision
Anti-cheat is not in v1. The client is never trusted: events are declared, typed,
schema-validated and rate-limited. The server decides ownership and authority. Resources are
signed. Scripts get only the capabilities they are granted (deny by default). Session tokens are
short-lived. Secrets never reach the client.

## Consequences
- Threat model and controls in [security.md](../security.md), including the STRIDE completeness
  table (§3.1) and the account-takeover controls (§9.1).
- Per-server bans are operator state checked at admission, never a central list
  ([ADR-0034](0034-per-server-bans.md)).
- Every host function checks a capability; every net event has a schema in the manifest ([ADR-0018](0018-scripting-experience.md)).

## Alternatives rejected
- Client-side anti-cheat in v1: large effort, defeated by layer-level access anyway.
- Implicit trust of events (FiveM default): the main source of FiveM server exploits.
