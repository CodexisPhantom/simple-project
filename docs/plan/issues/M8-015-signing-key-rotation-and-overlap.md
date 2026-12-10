# Signing-key rotation and the overlap window

- Milestone: M8 — Central services
- Labels: owner/dev-b, area/sixm-central, area/security, type/feature, status/provisional
- Size: S
- Depends on: M3-013, M8-001
- Budget: none

## Context

Every release embeds the services' Ed25519 public keys, so verification works offline forever; rotation
is how a key is replaced without a release
([services.md §3.3](../services.md#33-keys-rotation-and-what-is-embedded)). Three pieces have to agree:
the services sign with a `kid`, the release carries a set of keys by `kid`, and a server or launcher that
has been offline across a rotation can refresh through `GET /v1/signing-keys`.

The hard part is the overlap. A retired key must keep verifying until the longest artifact it signed has
expired, or in-flight tokens and tickets fail; and a key must stop verifying afterwards, or rotation
achieves nothing. [services.md](../services.md) open question 11 proposes one day past the last artifact
expiry and asks for confirmation — this issue is where that number is confirmed, written down and tested.

## Scope

- `crates/core/central/src/signing.rs`: load and select keys by `kid`; signing picks the newest `kid`,
  verification accepts every active one.
- `crates/core/central/src/app.rs`: `GET /v1/signing-keys` returning `kid → public key` for the current
  set, with the same encoding the heartbeat ack uses (M8-006).
- `crates/core/security/src/key.rs`: the embedded set accepts several `kid`s; the fixtures are checked
  in and the retired-key overlap constant lives in one place.
- `../services.md` §3.3: the runbook — generate a key, publish it under a new `kid`, ship it in the next
  release, keep the old one until `retired_at`, retire it, and what to do for a server offline across the
  whole window.
- `../decisions/0027-release-signing.md` is untouched: that is the update-manifest chain, a different key
  set (see Notes).

## Out of scope

- The release-key and root-key chain for update manifests: [ADR-0027](../decisions/0027-release-signing.md),
  M8-018.
- Resource signing keys, which belong to the server, not the services
  ([scripting.md](../scripting.md)).
- The certificate layout, the token layouts and their `kid` fields: M3-013.
- An automated rotation schedule, an HSM, and key custody. v1 rotation is a planned manual action.
- Client-side key caching beyond the embedded set: the embedded set plus `GET /v1/signing-keys` is the
  whole story.

## Acceptance criteria

- `cargo test -p sixm-central --test signing_flow` runs with two keys in the set: artifacts signed by
  either verify inside the overlap, and one signed by a retired `kid` fails afterwards
  (services.md §6 row 18).
- `cargo test -p sixm-security keys::tests::retired_kid_stops_verifying` and
  `keys::tests::unknown_kid_fails_closed` pin the verification side, including an unknown `kid` from a
  newer release.
- `cargo test -p sixm-central signing::tests::signing_keys_matches_embedded` asserts `GET /v1/signing-keys`
  and `PublicKeySet::embedded()` carry the same keys and the same `kid`s — the drift this endpoint exists
  to fix is exactly the drift this test forbids.
- The runbook exists in [services.md §3.3](../services.md#33-keys-rotation-and-what-is-embedded) as a
  numbered list with the concrete steps and the retired-key deadline rule, and the overlap value it states
  is the constant the code reads (`grep` transcript in the pull request).
- `cargo xtask check` / `cargo xtask layering` unaffected; `cargo clippy --workspace --all-targets --
  -D warnings` green; no `unsafe`.

## Notes / references

- Spikes that can change this issue: none
  ([services.md §7](../services.md#7-spike-dependencies)).
- Resolved (services.md open question 11, §3.3): the furnishing of one shared set with a 1-day
  overlap was wrong — it retires the key that signed 1-year certificates. The design is now two
  purpose-separated sets: auth kids retire at last-issuance + 15 min + 1 day grace; license kids
  retire only when every certificate they signed has expired or been re-signed, + 1 day. This issue
  confirms those constants in code (`grep` transcript per its acceptance criteria) rather than
  re-deciding them.
- Two key sets, deliberately separate: the services' signing keys (this issue) and the launcher's
  release-signing root and release keys ([ADR-0027](../decisions/0027-release-signing.md), M8-018). The
  four artifacts of [services.md §3.1](../services.md#31-token-format) use the first; the update manifest
  uses the second. Nothing verifies with both, and a reader who conflates them will delete the wrong key.
- Open question, one line to add to the tree: `crates/core/central/tests/signing_flow.rs` is not one of
  the seven test files in [services.md §1](../services.md#1-crates-and-modules); the alternative is to put
  the two-key test into `license_flow.rs`, where it does not belong.
- Rotation is a deploy action plus a release; there is no code path that retires a key on its own in v1.
  That is stated in the runbook so nobody waits for a timer.
- Related: [security.md §7](../security.md#7-identity-on-the-wire),
  [services.md §12](../services.md#12-what-a-fork-can-and-cannot-bypass) (forging tokens needs these
  private keys).
