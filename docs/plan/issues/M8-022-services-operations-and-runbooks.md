# Services operations: monitoring, backup/restore drill, runbooks

- Milestone: M8 — Central services
- Labels: owner/dev-b, area/sixm-central, area/services, type/chore, status/provisional
- Size: M
- Depends on: M8-001, M8-016, M8-019
- Budget: none

## Context

[services.md §13](../services.md#13-operations) decides the operations posture; until now it
was "release-blocking paperwork tracked outside the document", monitoring was observability's
general metrics with no services alert list, backups were M10's packaging problem (M8-001), and
nobody owned the key-compromise runbook. This issue wires the §13 list into code and drills it.
It is mostly checklists and one restore — which is exactly why it must be an issue: unowned
checklists do not happen.

## Scope

- Metrics/alerts: register the §13 services metrics (heartbeat/browse p99 histograms, 5xx rate,
  argon semaphore saturation, mail queue depth+oldest age, DB pool waiters, refresh-reuse
  revocations, ticket refusals by reason, report upload accept/reject, moderation queue depth)
  through `sixm-telemetry`; write the alert thresholds (services.md §13) as config with the
  runbook line each one maps to.
- Backup: scheduled PostgreSQL backup procedure documented and scripted in-repo
  (`ops/` or the deployment's existing home — this issue states where and why), RPO 24 h /
  RTO 4 h; signing-key backup procedure (offline, two copies, outside the database backup).
- **Restore drill**: restore the latest backup into a scratch instance, run the M8-019 exit
  flow (`--test exit_run`) against it, record date/duration/data-loss window in services.md
  §13's drill log. A drill that has not run is recorded as not run.
- Status page: static page served from outside `sixm-services` (hosting choice recorded here),
  manual update procedure in the runbook.
- Runbooks in services.md §13 (written/verified by doing, not by describing): incident response
  (severities, comms within 1 h for sev-1), services signing-key compromise (new `kid` per set,
  release/embed, force certificate re-fetch, `revoke_all` admin action — the action itself is
  code in `session.rs`, small), admin-token compromise (rotate per services.md §5, audit license
  rows by `issued_at`), account-disable procedure for ToS abuse (services.md §4.1).
- Documents: privacy page text (every services.md §10 row + the email provider as processor),
  acceptable-use terms for accounts/listings (the §6.4 moderation ladder is the enforcement
  text), abuse contact. Publication hosting is recorded with the status page choice.
- Data export: admin-run export of one account's own rows (accounts, sessions metadata —
  no hashes — licenses if operator, reports list) as a CLI/endpoint behind the admin token;
  self-service export is Later.

## Out of scope

- Failover/HA deployment (ADR-0035: single instance in v1; the runbook is restart-and-restore).
- Pager vendor selection beyond recording the choice; uptime SLOs beyond §13's thresholds.
- HSMs or automated key rotation (M8-015: manual, planned).
- Packaging/systemd/ACME provisioning (M10), except where the restore drill touches them.

## Acceptance criteria

- A scratch restore from a real backup runs `cargo test -p sixm-central --test exit_run` green;
  the drill (date, backup age = measured RPO, restore duration = measured RTO) is recorded in
  services.md §13. If no backup exists yet, the issue records the first backup being taken as
  part of the drill — "backups exist" is not an accepted end state.
- `session::tests::revoke_all_sessions` asserts the admin revoke-all action kills every chain
  of an account (and, in the all-accounts form used by the key-compromise runbook, of every
  account) while leaving license/listing rows intact.
- Each §13 alert threshold has a named metric and a runbook line; `grep` shows no threshold
  without a metric behind it.
- Privacy page + acceptable-use text exist as files in the repo with every §10 retention row
  represented (a test or checklist in the PR maps row → page sentence).
- Data export for a seeded account contains that account's rows and no other account's, and
  contains no password hash, refresh hash, or token (asserted).
- Supply chain: `cargo audit` + `cargo deny` gates are M0-011's (foundation), referenced by
  security.md §12; this issue does not duplicate them. If M0-011 slips past M8, the gap is
  recorded here rather than security.md implying coverage it does not have.

## Notes / references

- The restore drill is the load-bearing criterion; everything else is wiring and text.
- Related: [services.md §13](../services.md#13-operations),
  [ADR-0035](../decisions/0035-single-instance-services-v1.md) (why no failover),
  [security.md §12](../security.md#12-controls-matrix) (supply-chain row).
