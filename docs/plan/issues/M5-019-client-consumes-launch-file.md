# Client consumes the launch file and connects

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-host, type/feature, platform/windows, status/provisional
- Size: M
- Depends on: M5-006, M2-017, M4-007
- Budget: none (startup path, not per frame)

## Context

The launcher and the game process never share a socket. The launch file is the whole channel: the
launcher writes `%LOCALAPPDATA%\SixM\launch\pending.json` before the spawn, and the DLL consumes it
once, renames it to `pending.used.json` and echoes the nonce into the status file so the launcher can
prove the two belong together
([launcher.md §9.2](../launcher.md#92-handing-the-target-server-to-the-dll)). The write side and the
parse are M5-006; without this issue nothing in the DLL ever reads the file, so "direct connect" reaches
no server and the `sixm://` handler (M5-016) only spawns a window.

`sixm-layers::handoff` (`crates/adapters/layers/src/handoff.rs`, not behind the `install` feature, so
the DLL links no install code) already does the launch file's write, read and consume. In the game
process `sixm-host` calls consume at start-up — after logging is up, on the worker thread, never in
`DllMain` — and passes the resulting `ConnectTarget` to `sixm-client-core::connect`
([game-adapter.md §3](../game-adapter.md#3-entering-the-process)). This issue lands that step and the
hand-off to the connect state machine.

## Scope

- `crates/adapters/layers/src/handoff.rs`: the consume side as the DLL calls it — not behind the
  `install` feature — returning the parsed `ConnectTarget` plus the nonce, and refusing a file that is
  stale, already consumed or malformed.
- `crates/adapters/host/src/attach.rs`: the start-up step in the worker body — consume the launch file
  after logging is up, log the outcome and the nonce, and surface a refusal as a status-file phase
  rather than a panic.
- `crates/core/client/src/connect.rs`: the connect state machine takes the consumed `ConnectTarget`
  instead of an address typed into a console.
- `apps/client/src/lib.rs`: pass the consumed target through the existing wiring to
  `sixm-client-core`; the app holds no logic (rule 6).
- `crates/adapters/layers/tests/handoff.rs`: the consume fixtures — fresh, stale, consumed and nonce
  mismatch.

## Out of scope

- Writing the launch file, the address shapes, `sixm://` parsing and the freshness constant: M5-006.
- The launch payload's ticket field and the expiry rewrite: M8-017.
- The status file's format, its phases and its write side: M2-017. This issue only reads the nonce back
  for the log line.
- The launcher-side comparison and the stale-DLL dialog: M5-007 and M5-009.
- Dialing, handshaking, admission and spawning remote entities: M3-003, M3-004 and M4-007.
- A launcher relay for the game's QUIC traffic: only if M1-006 says the DLL cannot reach the server
  directly, and then it is an ADR plus its own issue.

## Acceptance criteria

- `cargo test -p sixm-layers --test handoff` runs `consume_fresh_file_returns_the_target`: a fixture
  launch file with a valid nonce and a `created_at` inside the freshness window parses to the
  `ConnectTarget` the fixture wrote, and `pending.used.json` exists afterwards.
- `cargo test -p sixm-layers --test handoff` runs `consume_stale_file_is_refused`, asserting the same
  120 s boundary M5-006 sets, and `consume_consumed_file_is_refused_once`, which presents the same file
  twice and gets `AlreadyConsumed` the second time.
- `cargo test -p sixm-layers --test handoff` runs `consume_nonce_mismatch_is_reported`: a status file
  whose nonce differs from the consumed file's is reported, and no connection is started for it.
- `cargo test -p sixm-host` includes `attach::tests::startup_consumes_the_launch_file_before_connecting`,
  which drives the worker body with a fixture file and a fake sink and asserts the order: log ready,
  consume, connect attempt.
- In-game check, recorded in the M5 exit note: the launcher connects to a server by address and the
  client reaches that server without an address typed anywhere in the game, the status file showing
  `connected`; the same start with no launch file present leaves the client idle, connected to nothing,
  and logs why.
- `cargo xtask layering` passes and `sixm-client.dll` contains no `install`-feature code path from
  `sixm-layers`.

## Notes / references

- Spikes that can change this issue: M1-001 (what the DLL can do at load time decides whether the
  consume runs on the worker thread before or after image discovery, and whether a minidump is the only
  evidence a refused file leaves) and M1-012 (whether `SIXM_LAUNCH` survives the Proton wrapper scripts,
  which decides whether the fixed-path fallback is the only way to find the file on Linux).
- `sixm_proto::DEFAULT_PORT` is M3-001's constant; this issue uses whatever the consumed target carries
  and never defaults a port itself.
- The read side is a one-shot consume: a second start of the same layer finds no file, so developer
  workflows that bypass the launcher (M5-014's `SIXM_LAUNCH`, `sixm://`) are the only ways to connect
  from the game side.
- Related: [launcher.md §9](../launcher.md#9-starting-the-game-and-direct-connect),
  [networking.md](../networking.md) (the connect state machine), [ADR-0011](../decisions/0011-delivery-launcher.md).
