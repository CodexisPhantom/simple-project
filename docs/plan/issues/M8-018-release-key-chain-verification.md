# Release-key chain verification of the update manifest

- Milestone: M8 — Central services
- Labels: owner/dev-a, area/launcher, area/security, type/feature, status/provisional, platform/windows
- Size: S
- Depends on: M5-005
- Budget: none

## Context

[ADR-0027](../decisions/0027-release-signing.md) chose two tiers: an offline root key held on hardware
tokens, and a release key that CI holds inside a protected environment, certified by the root with an
expiry — **initial 90 days, tune in M8** — and revocable by a root-signed revocation. The launcher pins
only the root, so rotating the release key needs no launcher release; losing the root needs one.

M5-005 builds the manifest: schema, channels, trust anchors and anti-downgrade. What that issue cannot
finish is the chain above the manifest, because the expiry and the revocation list are M8 decisions. This
issue adds the root → release key → manifest → per-file step and the numbers behind it, on top of the
`crates/core/security/src/signature.rs` and `crates/adapters/layers/src/manifest.rs` that M5-005 creates.

## Scope

- `crates/adapters/layers/src/manifest.rs`: verification of the release-key certificate against the pinned
  root before the manifest signature is checked, then the manifest's per-file hashes.
- `crates/adapters/layers/src/manifest.rs`: the release-key expiry check and the root-signed revocation
  list — a revoked release key refuses every later update and keeps the installed DLL.
- `crates/core/security/src/signature.rs`: keyed-by-`key_id` verification reused for the two tiers, with
  the root's key id pinned in the launcher and the release key's id taken from its certificate.
- `crates/adapters/layers/tests/manifest.rs`: fixtures generated from a throwaway root and release keypair
  in the test, never the production anchors.
- `../decisions/0027-release-signing.md`: the decided expiry, with its derivation, replacing "initial: 90
  days, tune in M8".

## Out of scope

- The manifest schema, the channel rules, `TRUST_ANCHORS` and anti-downgrade: M5-005.
- Download, staging, `--apply-update`, rollback and the error file: M5-005 and M5-003.
- The root or release key custody procedure, the hardware tokens, the CI environment and its approval
  gate: an operator runbook, tracked with the release process.
- Services signing keys: M8-015. The two key sets are separate (see Notes).

## Acceptance criteria

- `cargo test -p sixm-layers tests/manifest.rs` covers the chain: a valid root-signed certificate and a
  valid manifest install; a certificate signed by a key that is not the pinned root refuses; a manifest
  signed by a key whose certificate has expired refuses; a file whose hash does not match refuses
  (services.md-style table, security.md work order row 20).
- `cargo test -p sixm-layers tests/manifest.rs release_key::tests::revoked_key_keeps_installed_dll` applies
  a root-signed revocation and asserts every later update is refused while the installed DLL and its
  version stay untouched.
- No test uses a production key: `grep -rn "TRUST_ANCHORS" crates/adapters/layers/tests` shows fixtures
  only, and the test keypairs are generated in-test (launcher.md §6's rule).
- The expiry decision is written into [ADR-0027](../decisions/0027-release-signing.md) with its derivation
  (how long a release train may stall before every launcher refuses updates) and the code reads the
  certificate's own expiry rather than a constant.
- `cargo test -p sixm-layers` and `cargo test -p sixm-layers --features install` both green; the `install`
  gate stays honoured, so the client DLL does not link this code.
- `cargo clippy --workspace --all-targets -- -D warnings` green.

## Notes / references

- Spikes that can change this issue: none. No M1 spike answers a signing question
  ([launcher.md §7](../launcher.md#7-spike-dependencies)); the manifest's CEF layout dependency (spike 8)
  is M5-005's, not this issue's.
- Overlap with M5-005 is deliberate and needs the owner's confirmation: that issue owns the manifest
  schema, channels, trust anchors and anti-downgrade, this one owns the root → release-key chain and the
  expiry decision. If the owner prefers one issue, the row from
  [security.md](../security.md) work order 20 merges there and this id is dropped; the milestone report
  lists the option.
- The two-tier chain is about shipping code to players' game processes, where a stolen key is permanent
  ([launcher.md §7.1](../launcher.md#71-manifest-and-signature)). The services' `kid` set (M8-015) is
  about accounts and licenses. Nothing verifies with both sets; conflating them is how a root key ends up
  on a build server.
- Related: [ADR-0027](../decisions/0027-release-signing.md),
  [launcher.md §7.1](../launcher.md#71-manifest-and-signature) (manifest and signature shape).
