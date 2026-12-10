# License keys: issue, bind, revoke

- Milestone: M8 — Central services
- Labels: owner/dev-b, area/sixm-central, area/services, type/feature, status/provisional
- Size: M
- Depends on: M8-001, M8-012, M3-013
- Budget: none

## Context

Three objects, deliberately not conflated ([services.md §5](../services.md#5-license-keys)): the
**license key** (32 random bytes, shown once, stored as SHA-256, authorises requests about that license),
the **server identity key** (generated on the operator's machine, M8-012), and the **license
certificate** (the services' Ed25519 signature over license id, server key, validity and `max_players`).
The certificate is what lifts developer mode and lists a server, so this issue is where
[ADR-0009](../decisions/0009-server-licensing.md) becomes mechanical rather than aspirational.

Issuance in v1 is manual: a maintainer calls the admin API with a privileged token
([services.md](../services.md) open question 4, resolved). Self-service issuance, payments and an
operator console are out of scope, so the admin guard is the whole authorisation story and has to be
right.

## Scope

- `crates/core/central/src/license.rs`: `POST /v1/licenses` (admin token) — create the row, return the
  32-byte key exactly once, store only `key_hash`.
- `crates/core/central/src/license.rs`: `POST /v1/licenses/certificates` (license key as the credential)
  — verify the key hash, sign a `LicenseCertificate` through `signing.rs` for the presented public key,
  handle rotation by moving the current `server_key` to `previous_key` with a `previous_until`.
- `crates/core/central/src/license.rs`: `POST /v1/licenses/{id}/revoke` (admin token) — `status = 1`,
  `revoked_at`, `revoke_reason`, **and clear `listing.server.listed` for that license in the same
  transaction**. Revocation has three speeds (services.md §5): ticket minting stops at the gate
  (M8-005), the browser row vanishes at once (this issue + the §7 active-license filter), and the
  server's own fallback lands at its next heartbeat (M8-006/M8-014). Without the `listed = false`
  here, effect (b) depends on nobody having cached the row.
- `crates/core/central/src/license.rs`: the admin-token guard as a `tower` layer over the three admin
  routes, token read from config/env and never logged.
- `crates/core/central/migrations/0003_license.sql`: `license.license` as
  [services.md §3](../services.md#3-accounts-and-sessions) writes it.
- `crates/core/central/tests/license_flow.rs`: issuance, certificate, rotation, revocation.

## Out of scope

- Generating the operator's identity keypair and writing `sixm-license.toml`: M8-012 (verification side)
  and M8-014 (`--issue-license` in `apps/server/src/license.rs`).
- Minting join tickets against this license: M8-005.
- Registering or delisting a listing, and the heartbeat ack that carries `LicenseState::Revoked`: M8-006.
- Publishing or retiring signing `kid`s: M8-015.
- Payments, invoicing, a web console, operator self-service ([services.md §1](../services.md#1-scope-and-boundaries)).

## Acceptance criteria

- `cargo test -p sixm-central --test license_flow` covers: issue → certificate → verify against
  `PublicKeySet::embedded()`; rotate the bound key and both keys verify until `previous_until`; revoke
  and the next certificate request is refused.
- `cargo test -p sixm-central license::tests::certificate_layout_is_135_bytes` decodes the produced
  certificate with `sixm_security::token::license_certificate::LicenseCertificate` and round-trips
  `license_id`, `server_key`, `issued_at`, `expires_at`, `max_players` at the offsets of
  [services.md §3](../services.md#3-accounts-and-sessions).
- `cargo test -p sixm-central license::tests::max_players_zero_is_uncapped` pins the `0 = uncapped`
  convention, because a reader that treats `0` as "nobody may join" would silently break every
  uncapped license.
- `cargo test -p sixm-central --test license_flow` shows all three admin routes returning `401` with no
  token and `403` with a wrong token, and `license::tests::admin_token_never_logged` captures the
  tracing output of a successful call and asserts the token string does not appear in it.
- `cargo test -p sixm-central license::tests::license_key_is_shown_once` asserts the plaintext key is
  returned by `POST /v1/licenses` and is absent from every later response and from the database
  (`key_hash` only).
- Expiry is set to `issued_at + 1 year` and asserted by `license::tests::validity_is_one_year`; an
  expired license answers certificate requests with the same refusal shape as a revoked one.
- `cargo clippy --workspace --all-targets -- -D warnings` green; no `unsafe`.

## Notes / references

- Spikes that can change this issue: none. The services have no game-side dependency
  ([services.md §7](../services.md#7-spike-dependencies)).
- The doc's "1 year (initial)" certificate lifetime and the two-keys-per-license rotation window are
  numbers this issue writes and
  [services.md §5](../services.md#5-license-keys) records; a change goes back into that section.
- Resolved: the admin token is a 32-byte random secret from the environment
  (`SIXM_SERVICES_ADMIN_TOKEN`), never from the config file, constant-time compared, rotated by
  restart (services.md §5). Per-action tokens are Later; the compromise runbook is services.md §13.
- Resolved: `operator_email` retention is now a services.md §10 row — kept while the license exists,
  nulled 30 days after revocation (the row itself stays for audit). M8-016 enforces the nulling.
- Rotation window value: services.md §5 now fixes `previous_until` at **7 days** (initial). This
  issue asserts the stored deadline is `now + 7 days` on rotation; tuning goes through §5.
- Revocation semantics follow [services.md §5](../services.md#5-license-keys): no new tickets
  immediately, delisting within one heartbeat, connected players stay (open question 5, resolved).
  This issue owns only the state transition; M8-005 and M8-006 own the two effects.
- Related: [ADR-0009](../decisions/0009-server-licensing.md),
  [services.md §12](../services.md#12-what-a-fork-can-and-cannot-bypass) (what a fork can still do).
