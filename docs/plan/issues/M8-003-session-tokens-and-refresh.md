# Session tokens and refresh

- Milestone: M8 — Central services
- Labels: owner/dev-b, area/sixm-central, area/security, type/feature, status/provisional
- Size: M
- Depends on: M8-002, M3-013
- Budget: none

## Context

The session token is the only long-lived credential a player holds, and it never reaches a game server
([security.md §7.1](../security.md#71-session-token--launcher-to-services-15-minutes),
[D7](../../bootstrap/00-context.md)). The bytes are already fixed by M3-013:
`crates/core/security/src/token.rs` owns the 115-byte `SessionToken`, its `kid` and its
verification. This issue is the issuing side: login, mint, refresh rotation with reuse detection, revoke.

Refresh rotation uses `SELECT ... FOR UPDATE`, which is the capability that decided PostgreSQL over
SQLite ([services.md §2.1](../services.md#21-framework-and-database-proposals-for-owner-review)).
Reuse of a rotated token revokes the whole chain — the standard theft signal, and the reason
`session.session.parent_id` exists.

## Scope

- `crates/core/central/src/session.rs`: `POST /v1/sessions` (email + password, argon2 verify through
  M8-002's semaphore, reset `failed_attempts`, lockout after 10 consecutive failures with exponential
  backoff to 24 h, `403 EmailNotVerified`, identical body and dummy-hash delay for unknown account and
  wrong password, mint access + refresh).
- `crates/core/central/src/session.rs`: `POST /v1/sessions/refresh` with `FOR UPDATE`, row marked used,
  child row inserted, new pair returned; presenting an already-rotated token revokes every session in
  the chain.
- `crates/core/central/src/session.rs`: `POST /v1/sessions/revoke` (idempotent, 30/h per account, limits
  in M8-009).
- `crates/core/central/migrations/0002_session.sql`: `session.session` exactly as
  [services.md §3](../services.md#3-accounts-and-sessions) writes it, including `parent_id`,
  `refresh_hash bytea UNIQUE`, truncated `client_ip`, `user_agent varchar(128)`.
- `crates/core/central/tests/session_flow.rs`: login, refresh, reuse, revoke, expiry through the router.

## Out of scope

- The `SessionToken` encoding and verification themselves: `crates/core/security/src/token.rs`,
  delivered by M3-013.
- Publishing and retiring `kid`s: M8-015 owns the rotation runbook; the verification side that makes a
  retired `kid` fail is asserted here, on a two-key set.
- `POST /join-tickets`: M8-005.
- The per-route limit table and the semaphore policy: M8-009.
- Token storage on the client and in the launcher: M8-008.

## Acceptance criteria

- `cargo test -p sixm-central --test session_flow` covers, in one run: login returns a 115-byte access
  token and a 32-byte refresh secret; refresh rotates both; presenting the old refresh revokes every
  session in the chain; revoke is idempotent; a 30-day-expired refresh returns `401`.
- `cargo test -p sixm-central session::tests::concurrent_refresh_has_one_winner` runs two refreshes of
  the same token against the real database and asserts exactly one `200` and one `401`, which is the
  `FOR UPDATE` claim made in
  [services.md §2.1](../services.md#21-framework-and-database-proposals-for-owner-review).
- `cargo test -p sixm-central session::tests::reuse_revokes_chain` and
  `session::tests::revoked_session_mints_nothing`.
- `cargo test -p sixm-central session::tests::access_token_verifies_offline` decodes the minted bytes
  with `sixm_security::token::session::SessionToken` and verifies them against
  `PublicKeySet::embedded()`, so a format drift between issuer and verifier fails in CI.
- `cargo test -p sixm-central session::tests::retired_kid_stops_verifying` uses a two-key set, verifies
  a token under the retiring `kid` inside the overlap and refuses it after the overlap
  ([security.md](../security.md) work order row 18).
- Unknown-account and wrong-password responses are byte-identical and take the same time: asserted in
  `--test session_flow` with the two durations printed.
- `cargo clippy --workspace --all-targets -- -D warnings` green; no `unsafe`.

## Notes / references

- Spikes that can change this issue: none. No M1 spike answers a services question
  ([services.md §7](../services.md#7-spike-dependencies)).
- This issue carries the token half of [security.md](../security.md) work order row 18 ("Auth service:
  argon2id parameters, token minting, refresh rotation with reuse detection, `kid` rotation with
  overlap"). Its argon2id-parameter line is delivered by M8-002 and its rotation-operations line by
  M8-015; the split is declared in the milestone report.
- Lifetimes are initial and tuned here: access 15 minutes, refresh 30 days, refresh at 5 minutes
  remaining, skew allowance 60 s for the access token
  ([security.md §7.1](../security.md#71-session-token--launcher-to-services-15-minutes)). Skew is now
  per-artifact `min(60 s, lifetime/6)` (services.md §3.3): 60 s here, 10 s on the join ticket — the
  earlier flat "60 s on everything" tripled the ticket's usable window and is withdrawn. Any change
  is written back into that section.
- The "your session was used twice" mail needs M8-011's mailer; until then the reuse path logs and
  revokes. Recorded as a comment, not a silent gap.
- Related: [ADR-0008](../decisions/0008-identity.md), M3-013 (frozen id: keys, signatures, session
  token and join ticket), [services.md §4](../services.md#4-how-a-game-server-validates-a-player) (why
  the session token never goes to a server).
