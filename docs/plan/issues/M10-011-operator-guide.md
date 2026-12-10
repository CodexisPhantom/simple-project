# Operator guide: hosting a game server and the central services

- Milestone: M10 — Platforms
- Labels: owner/dev-b, area/server, type/docs, status/provisional, platform/linux
- Size: S
- Depends on: M10-001, M10-010
- Budget: none

## Context

M10-001 ships a game-server README inside its tarball and M10-010 packages the central services,
but no document answers an operator's actual questions in one place: how to host, what a license
is and where it comes from, which firewall ports everything needs, and how updates and backups
work. Operators are the audience [ADR-0013](../decisions/0013-platforms.md) names for Linux;
without this guide every support answer is re-derived from four subsystem documents.

## Scope

One checked-in operator guide (path decided with M10-001's tarball layout, linked from both
READMEs), covering:

- **Host a game server:** install from the M10-001 package, `server.cfg`/convars (M6-010's
  schema, no second config system), developer mode and its 8-player cap stated plainly, log and
  dump locations, `systemctl` lifecycle, upgrade keeping state.
- **Central services (running your own, or what production is):** the M10-010 unit, config
  template, ACME/domain prerequisites, database provisioning, backup/restore drill summary with
  its measured restore time.
- **Licensing:** what a license key is, that v1 keys are issued manually by the maintainers over
  the admin API (services.md open question 4 — self-service is Later), that an unlicensed server
  is capped at 8 players and absent from the master list, and what revocation does (delisting
  within one heartbeat interval; connected players stay, new joins refused — services.md open
  question 5). No licensing terms are invented here; the guide links the license text that ships
  in the packages.
- **Firewall ports, one table:** game server (the `sixm-proto` default port, QUIC/UDP owned by
  networking.md — the guide copies the value, never hard-codes a second one), central services
  HTTPS (TCP 443 for ACME HTTP-01 if that challenge is chosen, plus the services listener),
  PostgreSQL (loopback only — never listed as reachable). Every row states protocol, direction
  and who initiates.
- **Updates:** game server binary replace + restart (M10-001), services upgrade (M10-010),
  launcher/client updates are the manifest chain's business (launcher.md §7) and need no operator
  action; what a signed-manifest refusal looks like from the operator's side.
- **Troubleshooting pointers:** where each log lives (observability.md paths), the diagnostics
  zip for players, and the one health endpoint for services.

## Out of scope

- Player-facing install documentation (launcher.md §14 owns the shape; the guide links it).
- Commercial terms, pricing, or self-service license purchase (Later, services.md).
- Windows game-server hosting steps beyond one paragraph linking the same config schema.

## Acceptance criteria

- A fresh operator following only the guide brings up: game server accepting 8 bots in dev mode
  (M10-001's check), and — in the staging environment — central services passing `/v1/healthz`
  over TLS (M10-010's check). Both runs recorded with the guide version used.
- Every port in the table matches its owning document (`sixm-proto` default port,
  services.md hosting resolution); a review grep finds no numeric port in the guide that is not
  in that table.
- The licensing section states the cap, the delisting and the manual-issuance facts exactly as
  services.md open questions 4-5 fix them; no term appears here that services.md does not state.

## Notes / references

- This guide is the M10-001 "operator README" grown up: M10-001 keeps its in-tarball README
  (install/upgrade/uninstall), this guide is the cross-cutting document the tarball links to.
  Duplication between the two is a defect; the README states facts, the guide states the whole
  topology.
- Numbers carried over (heartbeat interval, restore time) cite their owning issue's transcript,
  not a re-measurement.
