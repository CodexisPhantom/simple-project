# Rate limits and abuse controls

- Milestone: M8 — Central services
- Labels: owner/dev-b, area/sixm-central, area/security, type/feature, status/provisional
- Size: S
- Depends on: M3-010, M8-003, M8-006
- Budget: none

## Context

Every route in [services.md §8](../services.md#8-rate-limits-and-abuse-controls) has a documented limit
with its derivation, and the numbers are initial: this issue tunes them. Three controls matter more than
the table: the argon2 semaphore of `2 x cores`, which is what actually stops a hash-flooding login storm;
the rule that `X-Forwarded-For` is never trusted, because TLS terminates in-process with no reverse proxy
([services.md](../services.md) open question 1, resolved); and `429` with `Retry-After` instead of a
silent drop, so a client can behave.

The bucket primitives already exist: `crates/core/security/src/rate.rs` ships `Bucket` and
`RateLimiter` with an injected clock in M3-010. This issue must use them rather than write a second
token bucket in the services (`DRY`; two implementations of the same arithmetic is how the two ends
disagree about a boundary).

## Scope

- `crates/core/central/src/rate_limit.rs`: the per-route table, keyed by `(route, key)` — per-account
  keys from the verified token, per-IP keys from the socket peer.
- `crates/core/central/src/rate_limit.rs`: the global backstop (300/min per IP) and the `429` response
  with `Retry-After`.
- `crates/core/central/src/rate_limit.rs`: the argon2 semaphore of `2 x cores` with `503` and
  `Retry-After: 1` when saturated, shared with M8-002's registration path.
- `crates/core/central/src/app.rs`: mount the limiter as `tower` middleware in front of the four
  context routers, one place, so a new route cannot forget it.
- `crates/core/central/src/rate_limit.rs`: body caps (1 KiB on auth routes, 4 KiB on the heartbeat —
  whose own documented cap is 512 B), and `Cache-Control: no-store` on every response carrying a
  credential.

## Out of scope

- `RateLimiter` and `Bucket` themselves: M3-010.
- Account lockout after consecutive failures: M8-003 owns the state, this issue only bounds the rate.
- Moving counters to a shared store and the sharding threshold: Later, trigger-checked in M9-012
  ([ADR-0035](../decisions/0035-single-instance-services-v1.md) — single-instance is the v1 decision,
  not an oversight; services.md open question 6 is resolved there). The diagnostics-upload and
  server-report limits are M8-021/M8-023's routes, added to the table here when they land.
- The generic per-message limits inside the game protocol: `sixm-security`'s own limits, M3-010.

## Acceptance criteria

- `cargo test -p sixm-central rate_limit::tests::bucket_refill_with_injected_clock` pins the refill and
  boundary arithmetic for every row of the table, using the same `Clock` type as the rest of the
  workspace.
- `cargo test -p sixm-central --test rate_limit_flow` is table-driven over the router: each documented
  route returns `429` with `Retry-After` at its limit and not one request earlier (services.md §6 row 15).
- `cargo test -p sixm-central rate_limit::tests::forwarded_for_is_ignored` sends `X-Forwarded-For` from
  ten different values and asserts the same per-IP bucket is charged, because no proxy is configured.
- A 1 000 rps burst of `POST /v1/sessions` from one address stays bounded: the recorded run shows the
  `429` rate, no `5xx`, and the argon2 semaphore never exceeding `2 x cores` concurrent hashes (measured
  by a gauge registered in `sixm-telemetry`).
- `cargo test -p sixm-central rate_limit::tests::hash_saturation_is_503` blocks the semaphore and
  expects `503` with `Retry-After: 1`.
- Every credential-bearing response carries `Cache-Control: no-store`:
  `rate_limit::tests::no_store_on_credential_routes` walks the credential routes and asserts the header.
- No second token-bucket implementation exists: `grep -rn "struct Bucket" crates/core/central/src`
  finds nothing, and `cargo xtask layering` stays green.
- `cargo clippy --workspace --all-targets -- -D warnings` green; no `unsafe`.

## Notes / references

- Spikes that can change this issue: none
  ([services.md §7](../services.md#7-spike-dependencies)). The trusted-proxy question is settled by the
  hosting decision (in-process TLS, no proxy), not by a spike.
- The table's numbers are initial and tuned here; changes go back into
  [services.md §8](../services.md#8-rate-limits-and-abuse-controls) in the same pull request, because
  that table is the reference a fork reads.
- Open question, one line to add to the tree: `crates/core/central/tests/rate_limit_flow.rs` is not one
  of the seven test files listed in [services.md §1](../services.md#1-crates-and-modules). Either that
  tree gains the row or the table-driven route test lives in `session_flow.rs`, which would hide the
  other routes' limits.
- Resolved: the refresh route keys its bucket by `sha256(presented_refresh_token)` — the token is
  opaque (no session id to parse pre-verification), and trusting an unverified claim would make the
  limiter rotatable at will (services.md §8). The per-account backstop applies after the row loads.
- Related: [security.md §7](../security.md#7-identity-on-the-wire) (what a limit protects),
  [services.md §9](../services.md#9-secrets-and-client-exposure) (no token in logs).
