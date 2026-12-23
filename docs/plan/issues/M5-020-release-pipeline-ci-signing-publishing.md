# Release pipeline: build, sign, publish, runbook

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/xtask, area/launcher, type/chore, status/provisional, platform/windows
- Size: M
- Depends on: M5-005, M5-012, M5-013
- Budget: none

## Context

Nothing in the plan produced a release: no issue built the artifacts, signed a manifest, published
a channel, or wrote down how a release key rotates or is revoked when compromised. Verification
existed (M5-005, M8-018) with no producer. This issue is the producer, and it follows
[ADR-0027](../decisions/0027-release-signing.md) (two-tier signing, protected CI environment,
runbook) and [ADR-0036](../decisions/0036-windows-code-signing.md) (Authenticode before hashing).

Trust boundary, stated once: CI holds the release key and the Authenticode key, never the root.
A CI compromise can ship a bad release until the root-signed revocation lands, which is why the
runbook below is part of this issue, not an afterthought.

## Scope

- `cargo xtask release` (or the CI step `architecture.md` gives `xtask`): build every artifact in
  one run — `sixm-client.dll`, the launcher per target triple, `sixm-ui-helper.exe` and the CEF
  bundle zip, and the Linux server/launcher archives — from a clean checkout at a tagged commit.
  Reproducible-build goal: two runs from the same commit produce byte-identical artifacts before
  Authenticode signing; the pipeline records both pre-signing and post-signing SHA-256 values and
  fails the release if a rebuild differs (paths, timestamps and build ids are the usual causes;
  dependencies that cannot be pinned reproducibly are named in the release notes, not hidden).
- Authenticode-sign the Windows binaries (ADR-0036, timestamped) **before** hashing, then compute
  `sha256`/`size` per artifact.
- Generate the channel manifest: `schema`, `channel`, next `sequence` (previous accepted value
  for that channel plus one; the pipeline reads the currently published manifest and refuses to
  go backwards itself), `published`, `expires_at` (initial 30 days), `[client]`, `[cef]`,
  `[[launcher.platform]]` rows. Write the signature file with the root-signed certificate and the
  signature (`ManifestSignature::to_text`), signed with the release
  key from the protected GitHub Actions environment (maintainer approval per release job,
  ADR-0027); the root key never touches CI.
- Publish `manifest.toml` + `.sig` and artifacts to `channels/<channel>/`, `beta` first; promote
  to `stable` only after the exit-test evidence the channel rules require (launcher.md §7.2).
  Promotion re-signs nothing: the same manifest bytes move channel only together with a new
  `sequence` for the target channel, because sequences are per-channel (launcher.md §7.1).
- A checksum/SBOM sidecar per release: per-artifact SHA-256 (pre- and post-signing where they
  differ) and a dependency list for the workspace, published next to the artifacts.
- The runbook as a checked-in page linked from ADR-0027: routine release-key rotation, emergency
  revocation, root rotation/loss, missed certificate or manifest expiry, and the AV-submission
  checklist with its per-vendor log (M5-021 owns the submissions, this pipeline owns the hashes
  they are made against).

## Out of scope

- Verifying manifests and the certificate chain (M5-005) and revocation (M8-018).
- Buying/issuing the Authenticode certificate and the AV submissions themselves (M5-021).
- Linux package formats (M10-001, M10-008) and services deployment (M10-010); this pipeline
  publishes their archives when those issues define them.

## Acceptance criteria

- One CI run from a tagged commit produces all artifacts, the signed manifest and the
  sidecar, with the release-job approval recorded; the job log shows the release key used from
  the protected environment and no root-key material present.
- Rebuild check: a second run from the same commit reproduces the pre-signing hashes exactly, or
  the pipeline fails and names the differing artifact.
- A launcher built from the previous release accepts the new manifest end to end (installs the
  new DLL, refuses a replayed previous manifest on `sequence`), recorded in the pull request.
- Publishing to `beta` before `stable` is enforced by the pipeline, and a `stable` publish with a
  sequence below the channel's current one is refused by the pipeline itself.
- The runbook page exists, is linked from ADR-0027, and covers rotation, compromise/revocation,
  root loss, and missed expiry in one pass each.

## Notes / references

- Spikes that can change this issue: none of the M1 spikes decide signing; M1-008 decides whether
  the CEF bundle is in the manifest at all.
- The 30-day `expires_at` and 90-day certificate life are initial values (launcher.md §13);
  tune here with data from the first release cycle.
- Reproducibility is a goal with a named fallback (record the difference), not a claim: if the
  Windows toolchain cannot reproduce, the release notes say so and the sidecar hashes are the
  trust anchor users verify against.
