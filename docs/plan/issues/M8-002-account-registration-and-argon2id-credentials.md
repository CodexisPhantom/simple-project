# Account registration, argon2id credentials and lockout

- Milestone: M8 — Central services
- Labels: owner/dev-b, area/sixm-central, area/services, type/feature, status/provisional
- Size: M
- Depends on: M8-001
- Budget: none

## Context

An account is an email plus a password and nothing else
([ADR-0008](../decisions/0008-identity.md)); the display name is a field, not an identifier, because
identity is the 16-byte `AccountId`. Registration is the only place where a password is hashed when no
session exists, so it is where the argon2id cost parameters are decided and measured.

The parameters are **m = 64 MiB, t = 3, p = 1**, RFC 9106's second recommended option, with a semaphore
of `2 x cores` bounding concurrency ([services.md §3](../services.md#3-accounts-and-sessions)). The
numbers are initial: the doc asks for them to be measured and tuned here (its work order step 7).

Two properties the handler must not break: the response is identical whether or not the address was
already registered (no enumeration oracle), and a wrong password takes the same time as an unknown
account (hash a dummy). Both are
[services.md §8](../services.md#8-rate-limits-and-abuse-controls) requirements, not niceties.

## Scope

- `crates/core/central/src/account.rs`: `POST /v1/accounts` — validate email and password shape,
  hash with argon2id, insert `account.account` unverified (`email_verified_at NULL`) plus an
  `account.mail_job` row, return `202`.
- `crates/core/central/src/account.rs`: the PHC-string round trip, the rehash-on-successful-login hook
  (self-describing parameters, no migration script), `failed_attempts` / `locked_until` bookkeeping
  helpers shared with the login path.
- `crates/core/central/src/account.rs`: `422` with a field list for a weak password or a malformed
  address; identical `202` body and identical timing for a duplicate address, plus the
  "already registered" mail job.
- `crates/core/central/src/app.rs`: register the argon2 semaphore in `AppState` so every hash goes
  through it (the route limits themselves are M8-009).
- `crates/core/central/tests/account_flow.rs`: registration through the router.

## Out of scope

- The verification mail worker, `POST /accounts/verify`, password reset and the provider itself: M8-011.
- Login, access tokens, refresh rotation: M8-003 (which owns the other half of `failed_attempts`).
- Account deletion and soft-delete purge: M8-016.
- The per-IP and global route limits: M8-009.
- Any UI: the launcher's login screen is M8-008.

## Acceptance criteria

- `cargo test -p sixm-central account::tests::phc_round_trip` and
  `account::tests::rehash_when_parameters_change` prove the PHC string is self-describing and that
  raising `m`/`t` re-hashes on the next successful login without a migration.
- `cargo test -p sixm-central account::tests::parameters_are_the_configured_ones` reads the produced
  hash's `m=`, `t=`, `p=` fields and fails if they differ from `Config` (services.md §6 row 7).
- `cargo test -p sixm-central --test account_flow` covers: a valid registration returns `202`; a
  duplicate address returns the same `202` status and body; a weak password returns `422` naming the
  fields; no response body contains the submitted password or the hash.
- Duplicate-address timing is within the noise band of the success path: the test registers twice and
  asserts the two durations differ by less than 20 % of the mean, with the numbers printed.
- The measurement the doc asks for is recorded as a comment block on this issue: 100 concurrent
  `POST /v1/accounts` on a 4-core machine, p99 latency and peak RSS, and the tuning decision
  (parameters unchanged or changed, with the new values also updated in
  [services.md §3](../services.md#3-accounts-and-sessions)).
- Semaphore saturation returns `503` with `Retry-After: 1`: `account::tests::semaphore_saturation_is_503`.
- `cargo clippy --workspace --all-targets -- -D warnings` green; no `unsafe`.

## Notes / references

- Spikes that can change this issue: none. No M1 spike touches the services
  ([services.md §7](../services.md#7-spike-dependencies)).
- The 40-60 ms per verification and the 512 MiB peak for a 4-core instance are estimates in
  [services.md §3](../services.md#3-accounts-and-sessions); the measurement above replaces them with
  numbers from the deployment hardware. The lockout policy (10 consecutive failures, 15 minutes
  doubling to 24 h) is [services.md §8](../services.md#8-rate-limits-and-abuse-controls) and is tuned
  there, not here.
- Email delivery is decided: an external transactional provider over HTTPS behind a `Mailer` trait
  ([services.md](../services.md) open question 2, and the decision recorded in the latest dev commits).
  This issue only writes the `mail_job` row.
- Related: [ADR-0008](../decisions/0008-identity.md),
  [security.md §7.1](../security.md#71-session-token--launcher-to-services-15-minutes),
  [services.md §10](../services.md#10-data-retention-and-privacy) (what may be stored).
