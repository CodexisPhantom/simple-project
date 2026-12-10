# Central services production packaging

- Milestone: M10 — Platforms
- Labels: owner/dev-b, area/sixm-central, type/chore, status/provisional, platform/linux
- Size: M
- Depends on: M8-001, M8-019
- Budget: none

## Context

M8-001 defers "TLS termination and ACME, deployment, systemd unit, backups, database
provisioning (M10 for packaging)" and M8-019 defers "a public staging deployment, DNS, ACME
certificates and the production database" to the same place — but no M10 issue owned either.
[services.md](../services.md) open question 1 already resolved the shape: TLS terminates
in-process with `rustls` and ACME certificates, no reverse proxy, one binary. This issue is the
production packaging against that resolution; M8 stays local-development shaped.

## Scope

- `sixm-services.service`: `Type=simple`, unprivileged `User=sixm-services`,
  `Restart=on-failure`, `StateDirectory=sixm-services`, `NoNewPrivileges=yes`,
  `ProtectSystem=strict` with only the state/config paths writable, stdout+stderr to the journal,
  `ExecStart` at the installed binary with the production config path.
- In-process TLS via the `rustls` listener M8-001 leaves room for, ACME issuance/renewal for the
  operator's domain (HTTP-01 or TLS-ALPN-01; certificates and renewals under the state directory,
  renewal failure logged at error level 30 days and 7 days out — initial values, tune here),
  and no `X-Forwarded-For` trust anywhere (services.md open question 1).
- Database provisioning: a documented, scripted path — create the PostgreSQL role/database,
  apply migrations with `sqlx` on boot as M8-001 does, least-privilege app role — plus the
  connection config template with no secrets in the repository (secrets arrive via environment
  or a `0600` config file, operator's choice, stated).
- Backups and the restore drill: scheduled `pg_dump` (custom format) to a directory outside the
  database host's state dir, retention stated in days, and one recorded restore into a scratch
  database proving `GET /v1/healthz` healthy and one account able to log in. A backup that has
  never been restored is not a backup; the drill is in the acceptance criteria, not a hope.
- Upgrade path: stop unit, replace binary, start unit, migrations apply on boot; rollback is
  the previous binary (migrations are additive-only by M8 rule — a destructive migration is a
  release-note event, not a routine upgrade).

## Out of scope

- The game server package (M10-001) and the operator guide (M10-011) — this issue packages the
  central services only, though M10-011 documents both.
- Containers, orchestration, multi-instance services (M9 owns scale; services.md open question 6).
- Mail provider selection and DNS for the sending domain (services.md open question 2, M8).

## Acceptance criteria

- `systemd-analyze verify sixm-services.service` exits 0; on a clean VM the unit reaches
  `active (running)` from the packaged binary alone, journal shows one `event="start"` line
  (M8-001's shape), and `curl https://<domain>/v1/healthz` returns 200 over the ACME certificate
  with no browser warning. Transcripts in the pull request.
- The unit runs unprivileged, writes only under its state/config paths, and a kill/restart cycle
  recovers without operator steps.
- ACME renewal is exercised against the staging issuer: certificate obtained, service restarted
  onto it, expiry/renewal log lines present.
- Backup taken, database dropped in the scratch environment, backup restored, services healthy,
  one recorded login succeeds. The drill transcript and the measured restore time are in the
  pull request, and the numbers land in the operator guide (M10-011).
- No secret (database password, ACME account key, admin token) appears in the repository, the
  unit file, or the CI log (review grep recorded).

## Notes / references

- [services.md](../services.md) open question 1 is resolved (in-process TLS+ACME); this issue
  does not re-decide it. If ACME-in-rustls proves impractical during implementation, that is an
  ADR-level change reported to services.md's owner, not a silent swap to a proxy.
- M10-001 (game server) is the template for unit shape; the two units differ in user, state dir
  and ports, and M10-011 states both port sets in one place.
