# Windows code signing, SmartScreen and antivirus false positives

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/launcher, type/chore, status/provisional, platform/windows
- Size: S
- Depends on: M5-020
- Budget: none

## Context

The client DLL detours game code in the game process; that is malware-shaped behaviour to every
scanner that sees it, and the launcher is a new, unknown publisher to SmartScreen. The signed
update manifest ([ADR-0027](../decisions/0027-release-signing.md)) protects players after first
install but says nothing to Windows or an AV vendor at first download. This issue implements
[ADR-0036](../decisions/0036-windows-code-signing.md).

## Scope

- Procure and configure the Authenticode certificate for the project identity: type (OV/EV),
  issuer, cost and renewal recorded for the owner; the private key lives only in the protected
  release environment (M5-020), with timestamping on every signature.
- Sign, in the pipeline and before hashing: launcher executable, `sixm-client.dll`,
  `sixm-ui-helper.exe`. Record pre- and post-signing hashes in the release sidecar (M5-020).
- SmartScreen: publish the first signed build, record the exact warning text users see from an
  unrecognised publisher, and keep it in the install docs so the first-run experience is
  documented rather than surprising. Reputation builds per certificate + binary history;
  switching certificates resets it, which the release notes must state.
- Antivirus false positives: submit the signed launcher and DLL to Microsoft's false-positive
  portal and to the major AV vendors (the list is kept in the release runbook, M5-020) before
  the first public release and for every new hash thereafter; log vendor, detection name, hash
  submitted and answer. The client DLL will be flagged by someone; the runbook entry exists so
  support can answer with a name and a hash, not an apology.
- User-facing rule, verbatim in the install docs: never instruct a user to disable their
  antivirus, add an exclusion, or run as administrator to install SixM. A flagged build is a
  vendor-submission problem with a documented workaround link, not a user configuration change.

## Out of scope

- The manifest signature chain (ADR-0027, M5-005, M8-018) — Authenticode complements it, never
  replaces it; the launcher trusts updates through the chain, not Authenticode.
- Linux signing/notarisation: no equivalent gate in scope for v1 (M10).
- Any behaviour change to reduce detections (e.g. avoiding detours): the detour design is
  ADR-0023's; this issue manages reputation around it.

## Acceptance criteria

- A release built by M5-020 shows a valid Authenticode signature with timestamp on all three
  Windows binaries (`sigcheck`-style verification output in the pull request), and the manifest
  hashes match the signed bytes.
- The certificate facts (type, issuer, expiry, renewal owner) are recorded in the runbook;
  no private key material appears in the repository or CI logs.
- Microsoft and at least the vendors in the runbook list have a submission per shipped hash,
  logged with detection names where a vendor assigned one.
- Install documentation states the SmartScreen first-run experience factually and contains no
  "disable your antivirus" / exclusion / run-as-admin instruction (review check).

## Notes / references

- Open question for the owner, blocks procurement not code: OV vs EV certificate. EV historically
  carried instant SmartScreen reputation at higher cost and hardware-key requirements; OV is
  cheaper and builds reputation from installs. ADR-0036 records both honestly; the owner picks
  with real prices in hand.
- A revoked or expired certificate with timestamps still validates old binaries; revocation
  handling follows the ADR-0027 runbook shape via M5-020.
