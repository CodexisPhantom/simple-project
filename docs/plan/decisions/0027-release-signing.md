# ADR-0027: Two-tier release signing

## Status
Accepted

## Context
The launcher installs a DLL into every player's game process; a stolen signing key ships code to
all of them ([launcher.md](../launcher.md), [security.md](../security.md)). The team is two
developers; CI must be able to release without a person holding the key at hand.

## Decision
- An offline **root key** (Ed25519), held by the two maintainers on hardware tokens, never on CI.
  The launcher pins only the root public key.
- The root signs a **release key** certificate with an expiry (initial: 90 days, tune in M8). CI
  holds the release key as a secret of a protected GitHub Actions environment that requires a
  maintainer's approval per release job.
- The update manifest carries the release-key certificate; the launcher checks root -> release key
  -> manifest -> file hashes. A compromised release key is revoked by publishing a root-signed
  revocation and expires on its own.
- Anti-rollback is part of the manifest contract, not an afterthought: each channel manifest
  carries a monotonic `sequence` and an `expires_at`. The launcher records the highest accepted
  sequence per channel and refuses lower sequences, same-sequence-different-hash manifests, and
  expired manifests for new installs ([launcher.md §7.1](../launcher.md#71-manifest-and-signature)).
  An expired release-key certificate refuses the manifest the same way: installed software keeps
  running, nothing new installs, and the error names the expiry. Expiry refusing updates is what
  bounds a leaked release key even before a revocation ships.
- The chain verification itself is implemented by M8-018; the release pipeline that produces the
  artifacts and signs manifests is M5-020. Neither changes this decision.

## Runbook

One page per event; the release pipeline issue (M5-020) owns the steps in CI, this section owns
the decisions a tired maintainer must not improvise.

- **Routine rotation.** Before `not_after` (initial 90 days): generate a new release keypair in
  the protected CI environment, publish a manifest whose `[release_key]` certificate is signed by
  the root for the new key, and confirm one launcher accepts it end to end. The old key retires
  when its certificate expires; no launcher release is needed. Root rotation is the planned,
  rare exception: it ships in a launcher release (new pinned root) one cycle ahead of retiring
  the old root.
- **Release-key compromise.** Publish a root-signed revocation naming the compromised `key_id`
  (format: M8-018), bump the manifest `sequence`, and re-sign with a fresh release key. Launchers
  that fetched the revocation refuse the old key permanently; launchers offline past its
  certificate expiry refuse it anyway. Assume every artifact signed after the compromise is
  hostile until its hash is checked against a build log outside CI.
- **Root compromise or loss.** There is no in-band recovery: the pinned root is the trust anchor.
  Ship a launcher release pinning a new root (signed also under the old root if the old root is
  still trusted enough to sign the transition, which a compromise answer decides case by case),
  publish its SHA-256 and Authenticode identity on the release page (§14 of launcher.md), and
  treat every update served in between as untrusted. A lost root with no compromise is the same
  procedure minus the revocation.
- **Missed expiry.** If a certificate or manifest lapses because no release shipped, players keep
  their installed versions and get a refusal naming the expiry date. Recovery is a fresh
  root-signed certificate and a new manifest at a higher `sequence`; never extend a certificate
  backwards or accept an expired one "just this once".

## Consequences
- Rotating the release key needs no launcher update; rotating the root does (rare, planned).
- A launcher offline longer than the certificate life cannot update until it can fetch a manifest
  chained to a live certificate; Play with installed software is unaffected.

## Alternatives rejected
- One key on CI: a CI compromise is a permanent compromise of every player.
- One offline key, manual signing: blocks every release on a person and invites shortcuts.
- Pinning the release key in the binary: every rotation becomes a launcher release, and a stolen
  release key stays valid until every player updates.
