# `sixm-services` skeleton, database and migrations

- Milestone: M8 — Central services
- Labels: owner/dev-b, area/sixm-central, area/services, type/feature, status/provisional
- Size: S
- Depends on: M0-001, M0-002, M0-007
- Budget: none

## Context

One binary, one PostgreSQL database, four bounded contexts mounted by one `axum::Router`
([services.md §2](../services.md#2-service-topology)). [ADR-0024](../decisions/0024-central-services-crate.md)
moved the logic out of the app: the crate is `sixm-central` at `crates/core/central/`, and
`apps/services/` keeps a thin `main.rs` that reads config and calls
`sixm_central::build_router` — [00-context.md](../../bootstrap/00-context.md) §5.3 rule 6 (apps hold no
logic) is the reason the crate exists at all.

This issue is the frame every later M8 issue fills in: config, pool, migrations, router, keys, health.
The framework and database are *proposals* in [services.md §2.1](../services.md#21-framework-and-database-proposals-for-owner-review),
not decisions: `axum` on the tokio runtime the workspace already standardises on (D16), PostgreSQL 16
through `sqlx` because refresh rotation needs `SELECT ... FOR UPDATE`. The owner confirms or replaces
them before the first line is written (see Notes).

## Scope

- `crates/core/central/Cargo.toml` and a `crates/core/central/` member in the root workspace;
  `#![forbid(unsafe_code)]` like every core crate (rule 4).
- `crates/core/central/src/lib.rs`: crate doc with the four headings (Owns / Must not / Depends on /
  Entry points), `mod` lines, `pub use app::{build_router, AppState};`.
- `crates/core/central/src/error.rs`: one `Error` (thiserror) and `pub type Result<T>`.
- `crates/core/central/src/config.rs`: `Config` with documented defaults and byte sizes (bind address,
  database URL, pool size, services key set, admin token source, mail provider endpoint).
- `crates/core/central/src/db.rs`: `PgPool` construction, pool sizing, `sqlx::migrate!` on boot.
- `crates/core/central/src/app.rs`: `AppState` (pool, keys, clock, limiters, mailer) and
  `build_router(state) -> axum::Router`, mounting the four context routers.
- `crates/core/central/src/signing.rs`: load the services' Ed25519 keys by `kid`; the only module that
  signs anything ([services.md §3.3](../services.md#33-keys-rotation-and-what-is-embedded)).
- `crates/core/central/migrations/0001_account.sql`: the `account.*` schema of
  [services.md §3](../services.md#3-accounts-and-sessions) — `CREATE EXTENSION IF NOT EXISTS citext`,
  `account.account`, `account.email_verification`, `account.password_reset`, `account.mail_job`.
- `apps/services/Cargo.toml` and `apps/services/src/main.rs`: args, config, tracing through
  `sixm-common`, build the router, serve. No logic.
- `GET /v1/healthz`: liveness plus migration state, no version detail.
- `[workspace.dependencies]` entries for `axum`, `sqlx`, `ed25519-dalek`, `bitcode`, `uuid` and the
  time crate, pinned (rule 7).

## Out of scope

- Every handler of the four contexts: `account.rs`, `session.rs`, `license.rs`, `ticket.rs`,
  `listing.rs`, `browser.rs`, `mail.rs`, `rate_limit.rs` each land in their own issue.
- The remaining three migrations (`0002_session.sql`, `0003_license.sql`, `0004_listing.sql`): each
  issue adds its own.
- TLS termination and ACME, deployment, systemd unit, database provisioning (M10 for packaging;
  hosting is an operator task). Backup/restore *drill* and alerting wiring: M8-022 (services.md §13)
  — deferred from here on purpose, but an owner now exists.
- Any client-side code, any launcher code.

## Acceptance criteria

- `cargo test -p sixm-central` includes `config::tests::defaults_parse` and
  `config::tests::unknown_key_is_an_error`, pinning every default in one place.
- `cargo test -p sixm-central db::tests::migrations_are_idempotent` boots against the throwaway
  database named by `SIXM_TEST_DATABASE_URL`, applies `0001_account.sql` twice, and both runs succeed
  (services.md §6 row 6).
- `cargo run -p sixm-services` then `curl -si localhost:<port>/v1/healthz` returns `200` with the
  migration state and no version string; the same command with the database down returns `503` and one
  error log line.
- Boot writes one `event="start"` log line carrying `role="services"` (`Role::Services` from
  `sixm-telemetry`, [observability.md §2](../observability.md#2-logging)),
  visible with `cargo run -p sixm-services 2>&1 | head`.
- `cargo xtask layering` passes with the new crate, and the crate map row of
  [ADR-0024](../decisions/0024-central-services-crate.md) is the one the check reads (no layering
  exception added).
- `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --all --check` stay green;
  `grep -r "unsafe" crates/core/central/src` finds nothing.

## Notes / references

- Spikes that can change this issue: none. The services run on a machine with no game and no runtime
  layer, so no M1 spike answers a question here
  ([services.md §7](../services.md#7-spike-dependencies)).
- Open question, blocks the first line: [services.md §2.1](../services.md#21-framework-and-database-proposals-for-owner-review)
  records `axum` and PostgreSQL + `sqlx` as proposals for owner review, not decisions. If the owner
  picks something else, this issue's module tree is the part that changes; the four contexts do not.
- Open question: no module in the tree owns the listener and TLS/ACME termination. The candidates are
  `apps/services/src/main.rs` (single binary, in-process `rustls`, per
  [services.md](../services.md) open question 1 which resolved to in-process TLS with no reverse proxy)
  or a proxy the plan says it does not want. Needs a launcher.md-style module-tree edit before coding.
- Resolved in session C: every module except `apps/services/src/main.rs` sits in `sixm-central` under
  `crates/core/central/src/`, per [ADR-0024](../decisions/0024-central-services-crate.md), `config.rs`
  and `error.rs` included; services.md §1 draws the tree that way.
- `account.mail_job` is created here although the worker is M8-011: the table belongs to the account
  schema, and splitting one migration per issue is worse than one schema per context.
- Related: [services.md §3](../services.md#3-accounts-and-sessions) (schema),
  [ADR-0024](../decisions/0024-central-services-crate.md) (crate boundary),
  [architecture.md](../architecture.md#crates) (crate map row).
