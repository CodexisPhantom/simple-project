# Direct connect and passing the target server to the client

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-layers, type/feature, status/provisional
- Size: M
- Depends on: M3-001, M5-010
- Budget: none

## Context

The launcher starts the layer and the layer loads our DLL; the two never share a socket. The only
channel between them is a file: `%LOCALAPPDATA%\SixM\launch\pending.json`, written before the spawn
with a nonce, the target address, the launcher version, the channel and where the address came from.
The DLL reads it, renames it to `pending.used.json` and echoes the nonce into the status file so the
launcher can prove the two belong together
([launcher.md §9.2](../launcher.md#92-handing-the-target-server-to-the-dll), work order row 10).

`SIXM_LAUNCH` carries the same path for a user who starts the layer by hand, and the fixed-path
fallback accepts a file only inside a freshness window (initial 120 s) because a layer loads mods
before it maps the game image (`third_party/larp/apps/larp/src/main.rs:270-283`). Direct connect
itself accepts `sixm://<host>:<port>` and the address field in the four shapes `host`, `host:port`,
`ip:port` and `[v6]:port`, with the default port coming from `sixm_proto::DEFAULT_PORT` — the
launcher never hard-codes a port ([launcher.md §9.3](../launcher.md#93-direct-connect)).

## Scope

- `crates/adapters/layers/src/handoff.rs`: `LaunchRequest` (`nonce`, `created_at`, `target`,
  `channel`, `launcher`, `origin`), `write_pending`, `consume(dir, now)` with the freshness window and
  the single-use rename. `write_pending` creates the launch folder per-user only, writes to a temp
  name and renames into place (launcher.md §9.2); once M8 adds the join ticket field, the file
  keeps an owner-only ACL and the ticket is the only credential it ever carries.
- `crates/adapters/layers/src/status.rs`: `read(path)` and `watch(path, sink)` — the plumbing the
  comparison in M5-007 and the progress screen in M5-009 consume.
- `ConnectTarget` parsing for the four address shapes, `sixm://` URL parsing (strict shape,
  length cap, port range; userinfo/query/fragment/escapes refused — launcher.md §9.3), refusal of
  a malformed address before anything is spawned, and a `ConnectOrigin` of
  `uri | field | browser | last`. Origin `uri` never bypasses the Connect confirmation (M5-016).
- `crates/core/telemetry/src/paths.rs`: one `launch_dir()` next to `status_dir()`, as
  [launcher.md §9.2](../launcher.md#92-handing-the-target-server-to-the-dll) requires; no second path
  convention.
- `crates/adapters/layers/tests/handoff.rs` and `crates/adapters/layers/tests/status.rs` fixtures.

## Out of scope

- Registering the `sixm://` protocol handler and single-instance forwarding (M5-016).
- Spawning the layer with `SIXM_LAUNCH` in its environment (M5-014).
- The status file format, its phases and the DLL's write side (`M2-017`); this issue reads it.
- The status-to-screen mapping and the mismatch policy (M5-007, M5-009).
- A launcher relay: only if M1-006 says the DLL cannot reach the server directly, and then
  `handoff.rs` grows a relay address ([launcher.md §9.3](../launcher.md#93-direct-connect), R3, Q1).

## Acceptance criteria

- `cargo test -p sixm-layers --test handoff` runs
  `write_then_consume_roundtrip_renames_to_used`: the written file parses back to the same
  `LaunchRequest` and `pending.used.json` exists afterwards.
- `cargo test -p sixm-layers --test handoff` runs `stale_file_outside_the_window_is_ignored`: a file
  whose `created_at` is 121 s old is refused at the 120 s window, and the test asserts the boundary at
  120 s exactly.
- `cargo test -p sixm-layers --test handoff` runs `already_consumed_file_is_not_accepted_twice` and
  `nonce_mismatch_between_launch_and_status_is_reported`.
- `cargo test -p sixm-layers` includes `handoff::tests::address_shapes`: `host`, `host:port`,
  `ip:port`, `[v6]:port` all parse, no port takes `sixm_proto::DEFAULT_PORT`, and `sixm://host` with a
  malformed authority is refused.
- `cargo test -p sixm-layers --test status` runs `watch_emits_each_phase_transition_once` against a
  fixture writer that rewrites the file atomically.
- The payload contains no secret: `handoff::tests::payload_has_no_credentials` asserts the serialised
  JSON keys against the list in
  [launcher.md §9.2](../launcher.md#92-handing-the-target-server-to-the-dll), and the log line for a
  written launch file prints the nonce and the target only.
- `cargo test -p sixm-telemetry` includes `paths::tests::launch_dir_sits_next_to_status_dir`.

## Notes / references

- Spikes that can change this issue: M1-006 (if the client cannot reach the server directly, the
  payload's target becomes the launcher's loopback relay and `handoff.rs` grows a relay address) and
  M1-012 (whether `SIXM_LAUNCH` survives the Proton wrapper scripts, which decides if the fixed-path
  fallback is the only path on Linux).
- `sixm_proto::DEFAULT_PORT` is created by M3-001 through
  [networking.md](../networking.md) row 4 (`sixm-proto::version` plus `limits`). If that issue ships
  the protocol version without the port constant, this issue depends on a constant that does not
  exist yet — open question for the two owners.
- Resolved in session C: the read side is M5-019 — `sixm-host` calls `handoff` consume at startup, after
  logging is up and on the worker thread, and passes the `ConnectTarget` to
  `sixm-client-core::connect`. This issue still ends at the file and the parsed request.
- Freshness 120 s and the addressing rules are initial values tuned here
  ([launcher.md §13](../launcher.md#13-numbers-in-this-document)).
- The `origin` values are `uri | field | browser | last`; `browser` is unused until M8.
