# License file and server identity in `sixm-security`

- Milestone: M8 — Central services
- Labels: owner/dev-b, area/security, type/feature, status/provisional
- Size: S
- Depends on: M3-013
- Budget: none

## Context

The operator's side of [services.md §5](../services.md#5-license-keys): a file on the server machine
holding the license certificate and an Ed25519 identity keypair **generated locally**, so the services
never hold a secret that can impersonate a server and a services compromise cannot forge heartbeats for
honest servers. The file is `sixm-license.toml`, mode 0600 on Unix and owner-only ACL on Windows.

The same module owns the developer-mode question: "no license" is the absence of a valid certificate —
missing file, expired, or failing verification against the embedded key set — and the reason must be
logged, never guessed. That is [ADR-0009](../decisions/0009-server-licensing.md) made mechanical on the
server side, and it is why `DeveloperReason` is an enum rather than an `Option`.

This is a `sixm-security` issue, not a server-app issue: the file, the keypair and the fallback reasons
are what a test and `sixm-bot` reason about without a game or a database. The app-side wiring is M8-014.

## Scope

- `crates/core/security/src/license.rs`: `ServerIdentity` — generate, load, sign; the private key never
  serialises.
- `crates/core/security/src/license.rs`: `LicenseFile { certificate, identity }` — TOML load and save,
  `save()` applying 0600 / owner-only ACL, `verify()` against `PublicKeySet::embedded()`.
- `crates/core/security/src/license.rs`: `DeveloperReason` — `MissingFile`, `Unreadable`,
  `Expired`, `ForeignKey`, `BadSignature`, `ServerKeyMismatch` — each mapping to one log line.
- `crates/core/security/Cargo.toml`: the TOML and platform-ACL dependencies, in
  `[workspace.dependencies]` (rule 7).
- `crates/core/security/src/license.rs` `mod tests`: file round trip, permission bits, the four refusal
  reasons, and the rule that the private key is never written anywhere but the file.

## Out of scope

- Signing certificates (services side): M8-004.
- The `--issue-license` subcommand, the `[license]` config section and the request that obtains the
  certificate: M8-014.
- The admission decision that consumes the certificate: M3-005 and M3-013.
- The QUIC certificate and key pinning: `sixm-net`, per
  [security.md §7.3](../security.md#73-transport).

## Acceptance criteria

- `cargo test -p sixm-security license::tests::file_round_trip` saves and reloads a `LicenseFile`, and
  `license::tests::identity_survives_round_trip` proves the signing key is the same one after the round
  trip (a certificate that verifies does not prove the identity key was preserved).
- `cargo test -p sixm-security license::tests::file_is_owner_only` asserts `0600` on Unix and an
  owner-only ACL on Windows (`#[cfg(unix)]` / `#[cfg(windows)]` on the same test name), per
  [services.md §5](../services.md#5-license-keys).
- `cargo test -p sixm-security license::tests::expired_certificate_means_developer`,
  `::foreign_key_means_developer` and `::missing_file_means_developer` assert the three refusal reasons
  and the exact `DeveloperReason` returned, so the server log line cannot drift from the enum.
- `cargo test -p sixm-security license::tests::private_key_never_serialised` serialises a loaded
  `LicenseFile` back to TOML and asserts the private key bytes appear nowhere in the output.
- Padding and shorter-file cases: a truncated file, a file with an extra field, and a file whose
  `certificate` field is malformed each produce a distinct `DeveloperReason`, not a panic
  (`license::tests::malformed_file_is_a_reason_not_a_panic`).
- No secret in `Debug`: `license::tests::debug_does_not_contain_the_key` formats `ServerIdentity` and
  `LicenseFile` and asserts the key bytes are absent.
- `cargo clippy --workspace --all-targets -- -D warnings` green; no `unsafe` (core crate rule).

## Notes / references

- Spikes that can change this issue: none. `sixm-security` is game-agnostic and this module runs on the
  server machine, not in the game process
  ([services.md §7](../services.md#7-spike-dependencies)).
- This is [services.md](../services.md) work order row 5, which the plan sequences before row 11
  (certificate signing) because the services sign and the operator verifies; the two meet at the
  certificate layout M3-013 already fixed.
- Open question: the Windows ACL implementation needs `windows-sys` or `windows` in a core crate, which
  forbids `unsafe` by rule 4. Either the ACL call moves to `crates/adapters/layers/src/platform/windows.rs`
  with a trait here, or the core crate takes a safe wrapper dependency. `0600` on Unix is trivial; the
  Windows half is the one that needs a decision.
- Related: [ADR-0009](../decisions/0009-server-licensing.md),
  [services.md §11](../services.md#11-offline-and-lan-mode) (developer mode with no services at all),
  [security.md §9](../security.md#9-compromised-central-service) (what a services compromise still cannot
  do).
