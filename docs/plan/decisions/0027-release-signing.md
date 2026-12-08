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

## Consequences
- Rotating the release key needs no launcher update; rotating the root does (rare, planned).

## Alternatives rejected
- One key on CI: a CI compromise is a permanent compromise of every player.
- One offline key, manual signing: blocks every release on a person and invites shortcuts.
