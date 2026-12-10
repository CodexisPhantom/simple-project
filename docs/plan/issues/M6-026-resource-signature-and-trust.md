# `sixm-resources`: package signature and operator trust store

- Milestone: M6 — Scripting v1
- Labels: owner/dev-b, area/resources, area/security, type/feature, status/provisional
- Size: M
- Depends on: M6-003, M3-013
- Budget: none

## Context

Signing says who published a package, not that it is safe — which is exactly why the operator decides whom
to trust: `sixm sign` writes `resource.sig` beside the manifest, the server verifies the digest against a
trust store from `server.cfg`, and an unsigned resource starts only in developer mode, with a warning
([scripting.md](../scripting.md#3-data), [security.md](../security.md#10-resource-signing)). The signature
primitive stays in `sixm-security` so the launcher and the resources verify the same way
([security.md](../security.md#1-crates-and-modules)); this issue is security work-order step 14, whose only
home among the M6 titles is the CLI's `sign` command's other half.

## Scope

- `crates/core/resources/src/signature.rs`: sign and verify over the canonical digest, `resource.sig`
  (`version`, `key-id`, `signature`, TOML), reading and writing it through `sixm_security::signature`.
- `crates/core/resources/src/trust.rs`: the operator policy — accepted key ids, enabled
  `(name, version, digest)` triples, the `sv_trusted_key <key-id> <base64>` lines M6-010 parses, and the
  developer-mode exception that lets an unsigned resource start with one warning line.
- `load_archive`'s verification path: a package with a bad or missing signature fails with the expected and
  the actual digest in the message, and never reaches `validate`.
- `crates/core/resources/tests/`: `manifest_signature.rs`, `trust_policy.rs`, `tampered_file.rs` by the
  names [security.md](../security.md#1-crates-and-modules) gives them.

## Out of scope

- The ed25519 primitive and `KeySet`: M3-013.
- Generating the key, and where the publisher keeps it: the developer's own tooling; `sixm sign -k key` takes
  a path.
- Launcher update-manifest verification against pinned anchors: M5-005.
- Downloading a package and its signature from the server at join: M6-027. The signature this
  issue writes beside the manifest is the one the advertisement of
  [scripting.md](../scripting.md#46-sending-client-packages-to-the-client-at-join) carries; the
  client-side trust tiers (local trust store, authenticated server channel, developer mode) are
  M6-027's, and this issue's operator trust store stays server-side.
- Deciding whether signing is required: the operator's policy, expressed in the trust store here.

## Acceptance criteria

- `cargo test -p sixm-resources --test manifest_signature` packs and signs a fixture, verifies it, then flips
  one byte of a script and one byte of the signature: both fail closed, and the message carries the expected
  and the actual digest.
- `cargo test -p sixm-resources --test trust_policy` covers an unknown `key_id`, a revoked key id, a
  disabled digest, and a `(name, version)` that the policy does not enable — each refused with a reason the
  console can print.
- Developer mode: an unsigned package starts with exactly one warning line and the resource is listed in
  `resmon`; licensed mode refuses it. Asserted through M6-004's lifecycle start.
- A tampered file inside an otherwise valid archive is caught by the per-file hash from M6-003 before the
  signature is even checked: `cargo test -p sixm-resources --test tampered_file`.
- `cargo xtask layering` green: `sixm-resources` reaches `sixm-security::signature` and no lower crate.
- `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` green.

## Notes / references

- Spikes that can change this issue: none. The crate choice is a candidate, not a spike: a different
  `ed25519-dalek` alternative changes `signature.rs` only
  ([scripting.md](../scripting.md#7-spike-dependencies)), and M3-013 already fixes the primitive.
- Budget: none — verification runs once at load, off the hot path.
- Size note: the plan calls step 14 M, and it stays M here: three test files, the archive path and the policy
  are the bulk, not the crypto.
- Open question: whether `trust.rs` lives in `sixm-resources` (as
  [security.md](../security.md#1-crates-and-modules) shows) or whether the launcher needs the same policy
  from `sixm-security`. M5-005's update verification is a different anchor set, so the duplication is
  accepted for now and recorded.
