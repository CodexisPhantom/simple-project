# Launcher login flow

- Milestone: M8 — Central services
- Labels: owner/dev-a, area/launcher, area/security, type/feature, status/provisional, platform/windows
- Size: M
- Depends on: M5-001, M8-003, M8-014
- Budget: none

## Context

The launcher is the only place a player types a password, and it is the only place a refresh token may
live ([security.md §7.1](../security.md#71-session-token--launcher-to-services-15-minutes)): the access
token stays in memory, the refresh token goes to the OS credential store, and neither ever reaches the
game process — the game process runs remote code, which is why
[security.md §7.2](../security.md#72-join-ticket--launcher-to-server-60-seconds-single-use) hands it a
join ticket instead.

A second constraint comes from the diagnostics path: the launcher's log and the diagnostics zip are
user-shareable artifacts, so a token must appear in neither
([launcher.md §10](../launcher.md#10-log-and-crash-dump-export)). That is an acceptance criterion here,
not an aspiration.

## Scope

- `apps/launcher/ui/home.slint`: the account area (signed-out call to action, signed-in email and
  session expiry, sign out).
- `apps/launcher/src/screens/home.rs`: the state machine — signed out, refresh in flight, signed in,
  re-login required — with no policy beyond calling `ServicesClient`.
- `apps/launcher/src/wiring.rs`: build the `ServicesClient`, call `login`, `refresh` and `revoke`, and
  wire the OS credential store.
- `crates/core/security/src/services/services.rs`: `Session` handling that the launcher needs —
  refresh at 5 minutes remaining, trust `expires_at` from the response and never the local clock.
- Refresh-token storage: see Notes — the plan names no module for it. This issue's assumption is
  `crates/adapters/layers/src/platform/windows.rs` (the launcher's only Windows-specific module in the
  tree, which already owns ACL code) behind a small trait, so the Linux implementation stays M10.

## Out of scope

- Registration, email verification and password reset screens: registration is expected to stay on a
  web page for v1 ([services.md §1](../services.md#1-scope-and-boundaries) puts a web console in Later,
  so the launcher shows the error and links out; the reset flow's API is M8-011).
- The login, refresh and revoke endpoints: M8-003.
- Join tickets and the launch file: M8-017.
- Refresh-token storage on Linux (Secret Service or a `0600` file): M10, gated by the owner's answer to
  [security.md](../security.md) open question 5.
- Any token handling in the client DLL: none exists by design.

## Acceptance criteria

- Logging in against a local services instance reaches the signed-in state and shows the session
  expiry within 2 s of the response; a wrong password shows exactly one message with no field-level
  hint about whether the account exists (services.md §8's uniform-error rule, verified by eye and by
  comparing the two responses in the launcher log).
- The refresh happens at 5 minutes remaining: `cargo test -p sixm-security services::tests::refresh_before_expiry`
  drives a fake clock across 300, 299 and 301 seconds remaining and asserts one refresh call in the
  middle case.
- A token never reaches a log: `cargo test -p sixm-layers --features install report::tests::token_never_in_report`
  passes, and a manual login followed by *Export diagnostics* produces a zip in which
  `grep -i` for the access token, the refresh token and the password finds nothing (recorded in the
  pull request with the grep transcript).
- The refresh token survives a launcher restart (sign in, quit, start: signed in, no password prompt),
  and revoking the session from another client forces a re-login on the next start.
- Signs out locally and calls `POST /sessions/revoke`; with the services unreachable it still signs out
  locally and logs one line, because a stuck sign-out is worse than an unrevoked token.
- The launcher's cold start stays within 1 s and RSS within 80 MB with the account area present
  ([launcher.md §13](../launcher.md#13-numbers-in-this-document)).
- `cargo clippy --workspace --all-targets -- -D warnings` green; no `unsafe` outside the platform
  module, which keeps the `// SAFETY:` comment rule (rule 4).

## Notes / references

- Spikes that can change this issue: M1-012 only for the Linux half of token storage, which is M10 and
  not this issue
  ([security.md §7](../security.md#7-spike-dependencies)). Nothing here is on the client DLL's network
  path, so M1-006 does not apply: the launcher is a separate desktop process.
- Open question, blocks the storage half: no module in the launcher or `sixm-layers` tree owns a
  credential store. Candidates: `crates/adapters/layers/src/platform/windows.rs` (Windows-specific
  launcher code, already ACL-aware), a new `apps/launcher/src/credentials.rs` (app-level logic, against
  rule 6), or a `sixm-security` helper (a core crate cannot call DPAPI without `unsafe`). Needs a plan
  edit and the owner's call; this issue assumes the first and says so rather than inventing a path.
- Open question: which screen hosts the form. The screen table in
  [launcher.md §11](../launcher.md#11-ui-screens-slint) has no login screen, and the `ui/` tree has no
  `login.slint`. Home is the assumption; a dedicated screen is a plan edit.
- The access token in memory only is what lets M8-017 hand the game a 60-second ticket instead of a
  session token; a change here changes the security argument there.
- Related: [ADR-0008](../decisions/0008-identity.md),
  [services.md §3](../services.md#3-accounts-and-sessions) (lifetimes and the 5-minute refresh point).
