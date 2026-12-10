# Refresh-token storage on Linux

- Milestone: M10 — Platforms
- Labels: owner/dev-a, area/launcher, area/security, type/feature, status/provisional, platform/linux
- Size: M
- Depends on: M8-008, M10-002
- Budget: none

## Context

M8-008 puts the refresh token in the OS credential store on Windows (DPAPI) and explicitly
defers Linux to M10: "Refresh-token storage on Linux (Secret Service or a `0600` file): M10,
gated by the owner's answer to security.md open question 5." No M10 issue owned it, so a Linux
launcher could not keep a session across restarts. [security.md](../security.md) §7.1 fixes the
invariant this issue must preserve: the refresh token lives only in the launcher's credential
store, never in a log, a report, or the game process.

## Scope

- The credential-store trait M8-008 assumes (`crates/adapters/layers/src/platform/windows.rs`
  behind a small trait): implement the Linux backend in
  `crates/adapters/layers/src/platform/linux.rs`, behind the same trait, so `wiring.rs` gains no
  platform branch.
- Decision rules, in order:
  1. **Secret Service** (D-Bus `org.freedesktop.secrets`, via the `keyring`-family crate the
     workspace pins) when a session bus and a provider (gnome-keyring, KWallet, KeePassXC
     secret service) answer. Store under a fixed service/account name pair.
  2. **`0600` file fallback** when no Secret Service answers: one file under the per-user config
     dir, created `0600`, directory `0700`, written via temp+rename, containing only the refresh
     token. The fallback is chosen per start, not per install, and the choice is logged once
     (-backend name only, never the token) because support must be able to ask "which backend?".
  3. **Fail closed:** if neither backend can be created safely (unwritable config dir, provider
     refuses), the launcher signs in for this run only, keeps the token in memory, and says so in
     the account area. It never widens permissions on the fallback file to make it work.
- Migration: if the backend available at this start differs from the one that stored the token,
  try Secret Service first, then the file; on a successful read from the weaker backend, move the
  token to the stronger one available and delete the old copy.
- Signing out and uninstall delete from both backends (launcher.md §14).

## Out of scope

- Windows DPAPI storage (M8-008) and the login flow itself.
- Encrypting the fallback file with a passphrase prompt: that changes the sign-in UX M8-008
  froze; the `0600` file's protection is the per-user directory, stated as such.
- Headless/SSH-only sessions: no Secret Service and no display is exactly case 2, not a separate
  design.

## Acceptance criteria

- `cargo test -p sixm-layers --features install` (Linux CI) covers the backend selection:
  fake Secret Service present -> token stored there; provider absent -> `0600` file created with
  mode asserted; config dir unwritable -> in-memory-only sign-in with the warning state returned.
- The token survives a launcher restart in both backends, and revoking the session from another
  client forces re-login (M8-008's criteria, re-run on Linux).
- No token in any artifact: the M8-008 greps over log and diagnostics zip are re-run on Linux
  and recorded; the zip's launch-file ticket redaction (M5-008) is unaffected.
- Fallback file permissions are asserted by test (`0600`, parent `0700` where the platform
  honours modes); a pre-existing world-readable file at that path is refused, not chmodded
  silently and not read.

## Notes / references

- Spikes that can change this issue: M1-012 only for environment facts (does the Proton-launched
  context ever touch this code? No — the launcher is native; the token never enters the prefix).
- [security.md](../security.md) open question 5 asked "Secret Service through a new dependency,
  or a `0600` file". This issue answers: both, in that order, per start. Reported to
  security.md's owner.
- Dependency discipline: the keyring crate lands in `[workspace.dependencies]` pinned, no default
  features beyond the Secret Service backend (plan convention 7).
