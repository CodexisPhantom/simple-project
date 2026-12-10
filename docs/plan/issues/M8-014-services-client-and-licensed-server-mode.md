# Services client and licensed-mode wiring in `sixm-server`

- Milestone: M8 — Central services
- Labels: owner/dev-b, area/security, area/server, type/feature, status/provisional
- Size: M
- Depends on: M3-005, M8-005, M8-006, M8-012
- Budget: B5 (<= 16.6 ms per tick, unchanged)

## Context

Everything M8 builds so far is a service nobody calls. This issue is the caller: the
`ServicesClient` in `sixm-security` that the launcher and the server both use, and the three
modules that turn `sixm-server` from a developer-mode server into a licensed one
([services.md §1](../services.md#1-scope-and-boundaries) module tree, `apps/server/src/{config,license,
admission,listing}.rs`).

The rule the wiring must not break is the doc's first property: gameplay does not depend on the services
once a player is admitted. The heartbeat task is therefore a tokio task with its own retry schedule, never
work on the simulation thread, and a services outage must leave the server running, unlisted, and still
admitting players it had already admitted ([services.md §6](../services.md#6-master-list-and-heartbeat) F6).

`sixm-server` stays an app that wires crates (rule 6): the admission decision is
`sixm_security::admission` (M3-005), the file and the keypair are `sixm_security::license` (M8-012), the
ticket verification is M3-013, and the app builds and calls them.

## Scope

- `crates/core/security/src/services/services.rs`: `ServicesClient` — base URL, `rustls`, 5 s request
  timeout, retry with backoff, error mapping; methods `register`, `verify_email`, `login`, `refresh`,
  `revoke`, `request_join_ticket`, `browse`, `register_server`, `heartbeat`, `delist`.
- `crates/core/security/src/services/api.rs`: the request and response structs in pinned `bitcode`
  (plus serde where a human reads them), shared by client and services so one struct definition is the
  wire contract.
- `apps/server/src/config.rs`: the `[license]`, `[services]` and `[admission]` sections of `server.cfg`
  with the defaults of [services.md §3](../services.md#3-accounts-and-sessions).
- `apps/server/src/license.rs`: the `--issue-license` subcommand — generate the identity keypair, call
  `POST /v1/licenses/certificates`, write `sixm-license.toml` through M8-012's `LicenseFile::save`.
- `apps/server/src/license.rs` + `apps/server/src/main.rs`: the server console fingerprint line
  (M3-018 deferred this to "M8, the console line arrives with the licensed-mode work"). At licensed-mode
  start and after `--issue-license` succeeds, print one line: `server fingerprint: sha256:<hex>` —
  SHA-256 of the identity key's SubjectPublicKeyInfo via `sixm-net::identity`'s helper (M3-018), the
  same key that signs the QUIC certificate ([security.md §7.3](../security.md#73-transport), decided:
  one keypair). Also write `fingerprint` into `server.toml`'s `[server]` section when the file is
  managed by the server, so a direct-connect user can copy it without starting anything.
- `apps/server/src/admission.rs`: build the `Admission` from config (licensed with a verified
  certificate, or developer with a logged `DeveloperReason`), call it on every join, and surface the
  refusal message verbatim to the client.
- `apps/server/src/listing.rs`: registration at start, the heartbeat task at `next_interval_s`, the retry
  schedule (5 s, 15 s, then every interval), one log line per state change, and the delist-and-fall-back
  path on `LicenseState::Revoked`.
- `apps/server/src/main.rs`: wiring only.

## Out of scope

- The endpoints themselves: M8-003, M8-004, M8-005, M8-006, M8-013.
- The `Admission` type, the nonce cache and the admission modes: M3-005, M3-013.
- The launcher's use of `ServicesClient::login` and `::browse`: M8-008 and M8-007.
- Writing the ticket into the launch file: M8-017.
- Any client-DLL code path: the ticket arrives from the launcher (see Notes).

## Acceptance criteria

- `cargo test -p sixm-security services::tests::retry_schedule_is_5s_15s_interval` drives the retry logic
  with a fake clock and asserts the three documented intervals and that a success resets the state.
- A licensed server runs against a real services instance on localhost and, in one recorded run:
  registers, heartbeats, admits a player who arrives with a ticket, survives a revocation (admission drops
  to developer mode, the message names the reason), and re-lists after a services restart
  (services.md §6 row 16).
- Killing the services mid-session keeps the running players connected, stops the listing within 90 s, and
  recovers on the next successful heartbeat — asserted as an integration test in
  `crates/core/security/tests/services.rs` with a stub server, and once by hand (F6).
- `cargo test -p sixm-security services::tests::api_structs_round_trip` round-trips every request and
  response struct through `bitcode` and asserts the heartbeat stays inside its 512-byte cap with eight
  tags.
- B5 holds: over a 10-minute licensed run with the heartbeat task active, the server's per-tick histogram
  (server console `perf`) reports p99 ≤ 16.6 ms, identical within noise to the same run with
  `[services] enabled = false`. Both histograms are quoted in the pull request. No criterion bench is added:
  this issue adds a task beside the tick, it does not change tick code.
- `cargo test -p sixm-server` covers the config parsing and the `--issue-license` path against a stub
  services endpoint, including the file it writes (mode 0600) and the refusal it prints when the license
  key is rejected.
- `license::tests::issue_prints_fingerprint` runs `--issue-license` against the stub and asserts the
  printed line matches `sha256:<64 hex>` and equals `sixm_net::identity::fingerprint()` of the
  generated public key (the M3-018 known-vector helper), and that a licensed-mode start prints the
  same line from the loaded file — the console line M3-018 deferred, with its test.
- `cargo clippy --workspace --all-targets -- -D warnings` green.

## Notes / references

- Resolved in session C: the launcher requests the join ticket from the services
  ([security.md §7.2](../security.md#72-join-ticket--launcher-to-server-60-seconds-single-use) wins); the
  game process never calls the services and never holds an account token, so services.md §7 has no
  in-game HTTPS call, this issue needs no relay, and no spike gates it.
- This issue carries [services.md](../services.md) work order row 16 and the "licence enforcement at the
  master list" half of [security.md](../security.md) work order row 19 that is not already in M8-006.
- Open question: where `services.rs` gets its trust anchors for the services' TLS certificate. The client
  verifies the services' *signatures* offline against the embedded key set; the TLS hop itself needs
  either the WebPKI (ACME, services.md open question 1) or a pinned key. Whichever it is, the same answer
  must serve M8-007 and M8-008.
- Open question: the `[admission] mode = "auto"` resolution order when a license file is present but
  expired. [services.md §5](../services.md#5-license-keys) says developer mode with a logged reason; the
  config default "auto" needs the same ladder written down in one place.
- The heartbeat task must never block on the simulation thread; if it needs a snapshot of
  `players_online`, read an atomic counter, not the world (rule 6 and B5).
- Related: [risks.md](../risks.md) R3 (larp network sandbox), [ADR-0009](../decisions/0009-server-licensing.md).
