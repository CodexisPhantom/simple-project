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
parses, only after the signature verifies. Public keys are pinned in the launcher with a `key_id`, an
unknown `key_id` is a hard failure and never a fallback to another key.

The crypto primitive is `sixm-security::signature`, shared with M6 resource signing because crypto is
game-agnostic ([security.md](../security.md#5-work-order)); the pinned anchors, the manifest schema
and the channel rules live in `sixm-layers`. Channels are `stable` and `beta`, switching is an explicit
settings action, and an artifact older than the installed one is refused.

## Scope

- `crates/adapters/layers/src/manifest.rs`: `Manifest`, `Artifact`, `Channel`, `TrustAnchor`,
  `TRUST_ANCHORS` with `key_id` and `retires_after`, `verify(bytes, signature, anchors, wanted)`.
- Schema checks after the signature: `schema`, `channel` must equal the requested channel, `[client]`
  present, `[cef]` optional, `[[launcher.platform]]` rows keyed by target triple.
- Anti-downgrade rule and the `[launcher].min_version` comparison: a launcher older than the manifest
  demands offers self-update and refuses to install a client it cannot talk to.
- `crates/adapters/layers/tests/manifest.rs`: fixtures generated from a throwaway key pair inside the
  test; production anchors are never used in a test.
- Consume `sixm_security::signature::verify_detached(key, message, signature)` as delivered by
  M3-013, not a second implementation.

## Out of scope

- Fetching the manifest and the signature over the network, and the download of the artifact
  (M5-012).
- Storing the release key, its certificate and the CI environment that holds it
  ([ADR-0027](../decisions/0027-release-signing.md)); this issue pins public keys only.
- Signing anything: `cargo xtask` and CI produce the `.sig` files, outside this milestone.
- The channel switch UI (M5-009) and the version matrix on Home (M5-017).

## Acceptance criteria

- `cargo test -p sixm-layers --test manifest` runs `valid_manifest_with_matching_channel_verifies`.
- `cargo test -p sixm-layers --test manifest` runs `flipped_byte_in_the_manifest_fails_verification`
  and `unknown_key_id_is_a_hard_failure`: both refuse and name the reason, with no fallback to
  another anchor.
- `cargo test -p sixm-layers --test manifest` runs `requested_channel_must_match_the_manifest`: a
  `beta` manifest requested as `stable` is refused, not silently accepted.
- `cargo test -p sixm-layers --test manifest` runs `older_client_version_is_refused` unless the
  user switched channel, and `retires_after_makes_an_anchor_stop_matching` once the version passes.
- `cargo test -p sixm-layers --test manifest` runs `min_launcher_version_blocks_client_install`.
- `cargo xtask layering` passes: `sixm-layers` (adapter) depends on `sixm-security` (core), never the
  reverse.

## Notes / references

- Spikes that can change this issue: M1-008. The `[cef]` artifact, its version pinning and the size
  ceiling in the manifest follow from whether CEF works in the present hook at all
  ([launcher.md §7, spike table](../launcher.md#7-spike-dependencies)).
- Contradiction to settle: [ADR-0027](../decisions/0027-release-signing.md) describes a root key that
  signs a release-key certificate, with the certificate carried in the manifest and checked as
  root -> release key -> manifest -> hashes, while
  [launcher.md §7.1](../launcher.md#71-manifest-and-signature) pins release keys directly in the
  binary and selects one by `key_id` with no certificate. The `Manifest` struct in
  [launcher.md §2](../launcher.md#2-public-interfaces) has no certificate field, so this issue
  implements the pinned-anchor form and the certificate chain remains unimplemented until the owner
  picks one (see report).
- [security.md](../security.md#5-work-order) row 20 puts update-manifest verification in M8, while
  [launcher.md](../launcher.md#5-work-order) row 8 puts it in M5 and the frozen id M5-005 is in M5.
  This issue follows M5.
- `key_id` rotation ships one release ahead through `retires_after`; the rotation procedure itself is
  ADR-0027's, not this issue's.
- A realistic TOML example is [launcher.md §3](../launcher.md#3-data); the parser must reject unknown
  top-level keys so a typo cannot silently disable a check.
