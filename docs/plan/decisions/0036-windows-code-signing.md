# ADR-0036: Windows code signing and antivirus reputation

## Status
Accepted

## Context
The launcher installs a DLL whose job is to be loaded into a game process and detour game code
([launcher.md](../launcher.md), [ADR-0023](0023-detours.md)). To an antivirus engine or to
SmartScreen that behaviour is indistinguishable from malware injection, and an unsigned binary
starts with no reputation at all. The signed update manifest ([ADR-0027](0027-release-signing.md))
proves provenance to the launcher after first install, but it says nothing to Windows, to a
browser download manager, or to an AV vendor before the first run.

## Decision
- Every shipped Windows binary is Authenticode-signed: the launcher executable, the client DLL,
  and `sixm-ui-helper.exe`. Signing happens in the release pipeline (M5-020) after the build and
  before the manifest hashes are computed, so the manifest `sha256` covers the signed bytes —
  never sign after hashing.
- Signatures carry a trusted timestamp, so a certificate's later expiry or revocation does not
  invalidate binaries signed while it was valid.
- The signing certificate is bought/issued for the project identity (type — OV or EV — vendor and
  cost are an open question for the owner; EV historically granted instant SmartScreen reputation,
  OV builds it from download volume, and the plan does not guess which cost is acceptable). The
  private key lives in the same protected release environment as the release key of ADR-0027,
  never on a developer machine or in a build log.
- SmartScreen reputation and AV false positives are managed as a release task, not discovered by
  users (issue M5-021): submit the signed launcher and DLL to Microsoft and to the major AV
  vendors' false-positive portals before the first public release and on every release whose
  hash is new, keep the submissions list in the release runbook, and never tell users to disable
  their antivirus as the install instruction.
- If a vendor still flags the client DLL, the release notes name the vendor, the detection name
  and the hash, so a support answer exists before the first forum post.

## Consequences
- The download page shows a stable publisher name from the first download; after first install
  the §7.1 chain, not Authenticode, is what the launcher trusts for updates.
- Reproducible-build claims (M5-020) cover the pre-signing bytes; signing is a documented final
  step, and the SBOM/checksum list records both pre- and post-signing hashes.
- A signing-certificate compromise follows the ADR-0027 runbook shape: revoke, re-sign, republish.

## Alternatives rejected
- Ship unsigned and rely on the manifest chain: the chain cannot help the first download, and
  unsigned detour code maximises AV false positives.
- Self-signed certificate: proves nothing to SmartScreen or AV reputation systems.
- Microsoft Store / MSIX packaging for v1: a store-shaped install fights the per-user portable
  model ([ADR-0037](0037-per-user-distribution.md)) and the layer's own start mechanism.
