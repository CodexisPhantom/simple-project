# Retention jobs: IP truncation, purge, expired secrets

- Milestone: M8 — Central services
- Labels: owner/dev-b, area/sixm-central, area/services, type/feature, status/provisional
- Size: S
- Depends on: M8-002, M8-003, M8-004
- Budget: none

## Context

[services.md §10](../services.md#10-data-retention-and-privacy) is a table of promises about data the
services hold: client IP truncated at write and nulled after 30 days, heartbeat source IP kept 7 days,
verification and reset secrets deleted on use or at expiry, a deleted account soft-deleted for 30 days
then hard-deleted with cascade, refresh hashes gone at rotation. None of it happens by itself, and a
privacy page that promises it is only honest if a job enforces it.

The rules are also cheap: each is one `UPDATE` or `DELETE` on an indexed column, run on a timer, so this
issue is mostly about writing them once with a testable clock instead of scattering `now() - interval`
expressions across handlers.

## Scope

- `crates/core/central/src/account.rs`: `DELETE /v1/account` — soft-delete (`disabled_at`, sessions
  revoked), returning the 30-day recovery window in the body.
- `crates/core/central/src/account.rs`: the purge pass — hard delete after 30 days, cascading to
  `session.session`, `account.email_verification`, `account.password_reset` and `account.mail_job`.
- `crates/core/central/src/account.rs`: expired verification and reset secrets (`expires_at < now`)
  deleted, plus rows consumed more than an hour ago.
- `crates/core/central/src/session.rs`: client IP truncated to `/24` or `/64` at write, nulled 30 days
  after `last_used_at`; refresh hash cleared when a session row is revoked and aged out.
- `crates/core/central/src/listing.rs`: heartbeat source IP truncated at write (last-observed value
  only, overwritten each heartbeat); cleared 7 days after the server delists (services.md §10 — a
  live row's IP is current data, not history).
- `crates/core/central/src/license.rs`: `operator_email` nulled 30 days after revocation (§10 row).
- `crates/core/central/src/report.rs` (M8-021): diagnostics metadata rows deleted with their files
  at 30 days; server reports (M8-023) deleted at 90 days. This issue's periodic pass runs them.
- `crates/core/central/src/app.rs`: one periodic task started at boot, one pass per hour, one log line per
  pass with the row counts, using the injected `Clock`.
- `crates/core/central/src/config.rs`: the retention durations as named constants with their source
  comment, so the table and the code are one number each.

## Out of scope

- Every handler that writes the data: M8-002, M8-003, M8-004, M8-006.
- Operational retention (server metrics and logs, 30 days): the deployment's job, not the code.
- The provider's own retention for sent mail: the provider's setting, named on the privacy page.
- Ban lists: none here — bans are per-server files on operator machines, and the services hold no
  ban data to retain ([ADR-0034](../decisions/0034-per-server-bans.md); open question 8 resolved).
- Data export and the privacy page themselves, which the plan calls release-blocking paperwork.

## Acceptance criteria

- `cargo test -p sixm-central account::tests::ip_is_truncated_at_write` writes an IPv4 and an IPv6 address
  through the session and heartbeat paths and asserts `/24` and `/64` truncation before the row exists.
- `cargo test -p sixm-central --test retention_flow` uses a `VirtualClock` and asserts each boundary from
  both sides: an IP nulled at 30 days and not at 29; a heartbeat IP nulled at 7 days and not at 6; an
  expired verification secret deleted at expiry and not one minute before (services.md §6 row 17).
- `cargo test -p sixm-central --test retention_flow` covers account deletion: `DELETE /v1/account`
  soft-deletes and revokes sessions; at 29 days the row is still present; at 31 days the row and every
  child row are gone (`SELECT count(*)` on each of the four tables is zero for that id).
- `cargo test -p sixm-central retention::tests::pass_is_logged_once` asserts one log line per pass with
  the four row counts, and no personal data in it.
- The purge never touches a live row: a run against the seeded 2 000-listing fixture leaves the row count
  unchanged (`--test loadtest`'s seeding function is reused) — the guard against an off-by-one in a
  `WHERE` clause deleting the master list.
- `cargo clippy --workspace --all-targets -- -D warnings` green; no `unsafe`.

## Notes / references

- Spikes that can change this issue: none
  ([services.md §7](../services.md#7-spike-dependencies)).
- Open question, needs a plan edit: no module in the tree owns periodic maintenance. This issue spreads
  the passes across `account.rs`, `session.rs` and `listing.rs` with the timer in `app.rs`, which keeps
  every rule next to the table it touches (separation of concerns) at the cost of three entry points. A
  `maintenance.rs` module would be one place but a junk-drawer name by rule 3. Pick one before coding;
  the tests above name `retention::tests`, which presumes the second.
- `crates/core/central/tests/retention_flow.rs` is not one of the seven test files in
  [services.md §1](../services.md#1-crates-and-modules); whichever way the module question above is
  answered, that tree needs a row for it.
- The table in [services.md §10](../services.md#10-data-retention-and-privacy) is the specification; a
  duration change is an edit there first, this code second.
- `operator_email` retention is resolved in services.md §10 (nulled 30 days post-revocation) and
  scoped above; the earlier "no rule at all" note is withdrawn.
- Related: [security.md §9](../security.md#9-compromised-central-service) (what a stored IP could leak),
  [observability.md §3](../observability.md) (the crash-and-log side of retention).
