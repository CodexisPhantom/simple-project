# Signed update manifest and channels

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-layers, type/feature, status/provisional
- Size: M
- Depends on: M3-013, M5-010
- Budget: none

## Context

The manifest decides what every player runs, so a forged one is remote code execution in the game
process ([launcher.md §7.1](../launcher.md#71-manifest-and-signature), R7, D7). The signature is
detached Ed25519 over the exact bytes of `manifest.toml`, base64 in `manifest.toml.sig`; there is no
canonicalisation step, so what is hashed is what was served and the launcher hashes the same bytes it
parses, only after the signature verifies.

Trust follows [ADR-0027](../decisions/0027-release-signing.md): the launcher pins only the offline
**root** key; each manifest carries a root-signed release-key certificate, and verification runs
root -> release key -> manifest -> file hashes — an unknown root `key_id` is a hard failure and
never a fallback to another key. This issue builds the manifest schema, the pinned root anchors,
the anti-rollback fields (`sequence`, `expires_at`) and the manifest-signature check; the
certificate chain (root signature over the certificate, certificate expiry). Revocation is M8-018, which
builds on the types created here.

The crypto primitive is `sixm-security::signature`, shared with M6 resource signing because crypto is
game-agnostic ([security.md](../security.md#5-work-order)); the pinned root anchors, the manifest
schema and the channel rules live in `sixm-layers`. Channels are `stable` and `beta`, switching is an explicit
settings action, and a manifest whose `sequence` does not advance past the recorded value for its
channel is refused (launcher.md §7.1).

## Scope

- `crates/adapters/layers/src/manifest.rs`: `Manifest`, `ManifestSignature`, `ReleaseKeyCert`,
  `Artifact`, `TrustAnchor`, `TRUST_ANCHORS` (pinned **root** keys only, each with
  `retires_after`), `verify(bytes, signature, anchors, request)`. The certificate is in the signature
  file, not in the manifest ([ADR-0027](../decisions/0027-release-signing.md#signature-file)); its root
  signature and its expiry are checked here, revocation is M8-018.
- Schema checks after the signature: `schema`, `channel` must equal the requested channel,
  `sequence` and `expires_at` present and well-formed, `[client]` present, `[cef]` optional, `[[launcher.platform]]` rows
  keyed by target triple. Unknown keys are rejected.
- Anti-rollback rules (launcher.md §7.1): `sequence` below the recorded per-channel value is
  refused; equal `sequence` with a different manifest hash is refused; `now > expires_at` is
  refused for new installs. The `[launcher].min_version` comparison: a launcher older than the
  manifest demands offers self-update and refuses to install a client it cannot talk to.
- `crates/adapters/layers/tests/manifest.rs`: fixtures generated from a throwaway key pair inside the
  test; production anchors are never used in a test.
- Consume `sixm_security::signature::verify_detached(key, message, signature)` as delivered by
  M3-013, not a second implementation.

## Out of scope

- Fetching the manifest and the signature over the network, and the download of the artifact
  (M5-012).
- Storing the release key, its certificate and the CI environment that holds it
  ([ADR-0027](../decisions/0027-release-signing.md)); this issue pins the root public key only.
- Revoking a release key before its certificate expires (M8-018).
- Producing signed manifests at all: the release pipeline is M5-020; this issue consumes
  fixtures only.
- The channel switch UI (M5-009) and the version matrix on Home (M5-017).

## Acceptance criteria

- `cargo test -p sixm-layers --test manifest` runs `valid_manifest_with_matching_channel_verifies`.
- `cargo test -p sixm-layers --test manifest` runs `flipped_byte_in_the_manifest_fails_verification`
  and `unknown_key_id_is_a_hard_failure`: both refuse and name the reason, with no fallback to
  another anchor.
- `cargo test -p sixm-layers --test manifest` runs `requested_channel_must_match_the_manifest`: a
  `beta` manifest requested as `stable` is refused, not silently accepted.
- `cargo test -p sixm-layers --test manifest` runs `lower_sequence_is_refused`,
  `equal_sequence_different_hash_is_refused` and `expired_manifest_is_refused` (an `expires_at`
  in the past refuses a new install while leaving the installed DLL untouched), and
  `retires_after_makes_a_root_anchor_stop_matching` once the version passes.
- `cargo test -p sixm-layers --test manifest` runs
  `a_release_key_that_the_root_did_not_sign_is_refused` and `a_release_key_signs_only_while_it_is_valid`.
- `cargo test -p sixm-layers --test manifest` runs `min_launcher_version_blocks_client_install`.
- `cargo xtask layering` passes: `sixm-layers` (adapter) depends on `sixm-security` (core), never the
  reverse.

## Notes / references

- Spikes that can change this issue: M1-008. The `[cef]` artifact, its version pinning and the size
  ceiling in the manifest follow from whether CEF works in the present hook at all
  ([launcher.md §7, spike table](../launcher.md#7-spike-dependencies)).
- Resolved: [ADR-0027](../decisions/0027-release-signing.md) wins. launcher.md §7.1 and the
  signature file carry the release-key certificate, the pinned set is root keys only, and
  the chain is root -> release key -> manifest -> hashes. This issue checks the whole chain, because
  without its first step anybody could make a release key; M8-018 adds the revocation list. [security.md](../security.md)
  §9 describes the same root-pinned chain.
- [security.md](../security.md#5-work-order) row 20 puts update-manifest verification in M8, while
  [launcher.md](../launcher.md#5-work-order) row 8 puts it in M5 and the frozen id M5-005 is in M5.
  This issue follows M5.
- Root `key_id` rotation ships one release ahead through `retires_after`; release-key rotation is
  a new certificate in the signature file and needs no launcher release. Both procedures are the
  ADR-0027 runbook's, not this issue's.
- A realistic TOML example is [launcher.md §3](../launcher.md#3-data); the parser must reject unknown
  top-level keys so a typo cannot silently disable a check.
