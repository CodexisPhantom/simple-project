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
- The root signs a **release key** certificate with an expiry of 90 days (see below). CI
  holds the release key as a secret of a protected GitHub Actions environment that requires a
  maintainer's approval per release job.
- The signature file of the manifest carries the release-key certificate; the launcher checks root -> release key
  -> manifest -> file hashes. A compromised release key is revoked by publishing a root-signed
  revocation and expires on its own.
- Anti-rollback is part of the manifest contract, not an afterthought: each channel manifest
  carries a monotonic `sequence` and an `expires_at`. The launcher records the highest accepted
  sequence per channel and refuses lower sequences, same-sequence-different-hash manifests, and
  expired manifests for new installs ([launcher.md §7.1](../launcher.md#71-manifest-and-signature)).
  An expired release-key certificate refuses the manifest the same way: installed software keeps
  running, nothing new installs, and the error names the expiry. Expiry refusing updates is what
  bounds a leaked release key even before a revocation ships.
- The chain is verified from the first launcher that reads manifests (M5-005): without its first step
  anybody could make a release key. M8-018 added the revocation list; the release pipeline that produces
  the artifacts and signs manifests is M5-020. Neither changes this decision.
- Each of the two maintainers makes a root key on their own token, and the launcher pins both. Either
  one can sign a certificate, so a lost token is a planned rotation and not the loss of the root.
  Until the keys are pinned, `TRUST_ANCHORS` is empty and every manifest is refused.

### Signature file

`manifest.toml.sig` is the base64 of these 185 bytes, integers little-endian:

| Bytes | Field |
|---|---|
| 1 | version of the layout, `1` |
| 8 | `key_id` of the root key: the first 8 bytes of the SHA-256 over its SubjectPublicKeyInfo |
| 32 | release public key |
| 8 | `not_before`, Unix seconds |
| 8 | `not_after`, Unix seconds |
| 64 | Ed25519 signature of the root key over the 57 bytes above |
| 64 | Ed25519 signature of the release key over the exact bytes of `manifest.toml` |

It has fixed widths, like the tokens and tickets of [security.md](../security.md), and stands outside
the manifest, so nothing is parsed before its signature was checked. Whatever else a root key signs
has another length than 57 bytes, so that no signature fits two things.

### Revocation file

`channels/<channel>/revoked.sig` is there only once a release key was taken back. It is the base64 of:

| Bytes | Field |
|---|---|
| 1 | version of the layout, `2` |
| 8 | `key_id` of the root key |
| 32 each | the revoked release public keys |
| 64 | Ed25519 signature of the root key over everything above |

- It names whole keys and not their ids, so that the signed part never has the 57 bytes of a certificate.
- The launcher asks for it before the manifest. It writes the keys to `revoked-release-keys` in its data
  folder at once, whatever becomes of the manifest, and never takes one off again. So an old list does no
  harm, and leaving the list out later does not help a thief.
- A list that is damaged, or not signed by a pinned root key, stops the update. So does a server that does
  not answer. Only "404, no such file" means that no key was taken back.
- The limit: a launcher that never saw the list cannot know of it. Whoever has the key and also controls the
  update server can hide the list from it. For that launcher the expiry is the end of the leak.
- During a rotation of the root, sign the list with a root key that all supported launchers know.

### How long a release key lives

90 days, renewed after 60. The launcher has no such number: it reads the end in the certificate.
`cargo xtask release certificate` refuses more than 90.

- A manifest installs for 30 days. With a renewal by day 60, no manifest ever ends early because of its
  certificate, and the two maintainers have 30 days for the renewal.
- So a release train may stall for 30 days before launchers refuse to install, because of the manifest. Up to
  day 90 CI can end that alone, with a new number for the same files. After it a root key is needed.
- 90 days are also the longest use of a stolen key against launchers that never see the revocation.
- 30 days would need a hardware token every month, and one missed month stops every install. A year would
  need it once, and give a thief four times as long.

## Runbook

The steps are in [release-runbook.md](../release-runbook.md). This section owns
the decisions a tired maintainer must not improvise.

- **Routine rotation.** After 60 of the 90 days: generate a new release keypair in
  the protected CI environment, publish a manifest whose signature file has a certificate signed by
  the root for the new key, and confirm one launcher accepts it end to end. The old key retires
  when its certificate expires; no launcher release is needed. Root rotation is the planned,
  rare exception: it ships in a launcher release (new pinned root) one cycle ahead of retiring
  the old root.
- **Release-key compromise.** Publish a root-signed revocation of the compromised key
  (`revoked.sig`, above) in every channel, bump the manifest `sequence`, and re-sign with a fresh release key. Launchers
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
- The certificate as a table in `manifest.toml`: it must be parsed before anything vouches for it.
- X.509 certificates: a large parser in front of the check, for two fields that matter.
- Pinning the release key in the binary: every rotation becomes a launcher release, and a stolen
  release key stays valid until every player updates.
