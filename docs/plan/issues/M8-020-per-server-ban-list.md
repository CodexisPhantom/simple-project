# Per-server ban list

- Milestone: M8 — Central services
- Labels: owner/dev-b, area/security, area/server, type/feature, status/provisional
- Size: M
- Depends on: M3-004, M3-005, M8-012
- Budget: none

## Context

`Rejection::Banned` (`0x14`) is defined in the handshake (M3-004) and produced by nothing:
that issue says "M8 adds the ban list", and until now no M8 issue did. The design is decided
in [services.md §4.1](../services.md#41-per-server-ban-list) and
[ADR-0034](../decisions/0034-per-server-bans.md): bans are per-server, operator-owned, stored on
the server. There is no global list in v1, and this issue must not grow one.

## Scope

- `crates/core/security/src/ban.rs`: the ban store — entry `{ subject: AccountId | LocalId,
  reason (≤256 B), banned_by, banned_at, expires_at (0 = permanent) }`, `bans.toml` load/save
  (atomic temp-file+rename, owner-only per §5 file rules), cap 10,000 entries, corrupt file is a
  named boot error (never a silently emptied list), lazy expiry drop on check, removal on save.
- `crates/core/security/src/admission.rs`: consult the store after identity (ticket verified /
  local id presented), before the capacity check; hit returns `AdmissionError::Banned` carrying
  reason+expiry, mapped to `Rejection::Banned` (`0x14`) by the handshake (M3-004's codes).
- `apps/server/src/console.rs` seam (console framework is M3-011's): commands `ban <account-id |
  local-id | name> [duration] [reason]`, `unban <subject>`, `banlist`. Name lookup resolves
  against currently admitted / recently seen players on this server only; a name that matches
  nobody is an error naming that fact, never a wildcard.
- Audit: one log line per ban/unban/refusal (subject, reason class, expiry), rate-limited per
  security.md's audit rules; the store file is never logged.
- Script API half: `ban` / `unban` host functions behind the `players.ban` capability
  ([scripting.md](../scripting.md) §5, `players.wit`).

## Out of scope

- Any services-side ban storage, shared/global lists, or operator-to-operator sharing
  (ADR-0034 — rejected for v1; central account disabling for ToS abuse is services.md §4.1).
- Disconnecting already-admitted players (that is kick, optionally followed by a ban).
- Cross-server reputation or services.md §10 changes: ban files never leave the operator's machine.
- The capability enum itself: see Notes.

## Acceptance criteria

- `cargo test -p sixm-security ban::tests` covers: round trip; corrupt/truncated file is a named
  error, list not emptied; entry 10,001 refused; expired entry admits and is dropped; permanent
  entry (0) never expires; save is atomic (kill mid-save fixture leaves the old file intact).
- `cargo test -p sixm-security admission::tests::banned_account_refused` and
  `::banned_local_id_refused`: a banned subject gets `Banned` with the stored reason+expiry
  before the cap is consulted (a banned ninth player hears "banned", not "full"); an unbanned
  player at cap still gets `OverCap`.
- Integration (`crates/core/server` tests or bot scenario): console `ban` of a connected player
  does not disconnect them; their next connect is refused `0x14`; `unban` readmits them.
- `grep -rn "ban" crates/core/central/src` finds nothing: no services-side store was built
  (the ADR-0034 boundary, asserted).
- Developer-mode honesty test: renaming does not evade a local-id ban; regenerating the local
  id does (documented residual, services.md §4.1) — asserted so the limitation is a test, not a rumour.

## Notes / references

- Script API: `players.ban` capability and `ban`/`unban` with a closed `ban-duration` enum are in
  [scripting.md](../scripting.md) §5 and `players.wit`; this issue implements them with the console bans.
- Request for the networking owner: none — `Banned`/`0x14` already exist (M3-004); this issue
  is their first producer.
- Spikes that can change this issue: none.
- Related: [ADR-0034](../decisions/0034-per-server-bans.md),
  [security.md §4](../security.md#4-malicious-client) (the admission bullet),
  [services.md §4.1](../services.md#41-per-server-ban-list).
