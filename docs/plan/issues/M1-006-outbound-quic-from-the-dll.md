# Spike 6: outbound QUIC from the DLL under each layer

- Milestone: M1 — Research spikes
- Labels: owner/dev-b, area/sixm-net, type/spike, platform/windows
- Size: S
- Depends on: M1-001
- Budget: none

## Context

larp's network sandbox refuses connects and datagram sends to anything but loopback, but it is an
`HleModule` consulted only while larp binds **the title's** import slots
(`third_party/larp/crates/larp-hle/src/modules/net.rs:1-19`, `:834-838`;
`third_party/larp/crates/larp-loader/src/windows.rs:238-250`), and no detour targets the networking
DLLs (`crates/larp-loader/src/detour.rs:1-26`). A DLL loaded with `LoadLibraryW` should therefore reach
the real system `ws2_32`. larp-amd and ReVictory ship the same `net.rs` file (same SHA-256 in the
digest). This is R3 and the whole client half of the netcode depends on it: Q1 of
[answers-A.md](../../bootstrap/answers-A.md) is a design position, not a measurement
([networking.md §2.3](../networking.md#23-the-dlls-own-network-q1)).

If it fails, [networking.md](../networking.md) falls back to a relay in the launcher process behind the
same `Transport` trait, which costs a hop, two copies per datagram and a new ADR.

## Scope

- `crates/core/net/src/transport.rs` and `crates/core/net/src/quic.rs`: the minimum `quinn` client path
  the probe needs (explicit `0.0.0.0:0` / `[::]:0` bind of the server's address family, one ALPN, a
  datagram loop).
- A throwaway probe behind the `spike` feature in `apps/client/src/lib.rs`, driven from the worker after
  the DLL loads: QUIC handshake, then 60 s of datagrams at 30 Hz to a non-loopback host on the LAN,
  reporting sent, received, handshake time and the Win32 error of any failure.
- The probe server side: `apps/bot/src/main.rs` in listen mode, or a throwaway listener built from the
  same `quic.rs` path, so the two ends use the same code the product will.
- Explicit bind rule from §2.3: never a wildcard dual-stack bind (gotcha 10 in
  [third-party.md](../research/third-party.md#gotchas)).

## Out of scope

- The real handshake, admission, sessions and streams: M3-003, M3-004.
- The loopback relay: only sketched, and only if the probe fails
  (`crates/core/net/src/relay.rs` is the planned path, and an ADR is required before it is built).
- Bandwidth and latency budgets (B6): not measured here.
- HTTPS ticket requests from the game process: [services.md §7](../services.md#7-spike-dependencies) reads
  this spike's result as evidence for the same `ws2_32` path, but does not add a test here.

## Acceptance criteria

- In-game on larp: the probe completes a QUIC handshake to a non-loopback server and sustains 60 s of
  datagrams with a received/sent ratio of 1.0, logged with the handshake time. Recorded in
  [networking.md §2.3](../networking.md#23-the-dlls-own-network-q1) as the measured result, and R3 in
  [risks.md](../risks.md) is closed with the same line.
- In-game on larp-amd and ReVictory: the same run, `--execute` start arguments for larp-amd (its loader
  runs only for `run --execute`), with the result recorded per layer in §2.3.
- A negative control: the same probe built as a standalone `sixm-bot` binary against the same server
  proves the server side works, so a failure in game is attributable to the layer and not to the probe.
- If any layer fails, the record names the failing Win32 error, and §2.3's fallback paragraph is marked
  live with the M3 issue that would build the relay; no relay code is written in this spike.
- Written result: a "Spike 6 result" subsection in [networking.md §2.3](../networking.md#23-the-dlls-own-network-q1)
  per layer (larp, larp-amd, ReVictory) with the handshake time and the 60 s counters, plus one line in
  [services.md §7](../services.md#7-spike-dependencies) confirming or rejecting the HTTPS assumption it
  shares. Answers Q1 of [answers-A.md](../../bootstrap/answers-A.md) and R3. There is no ADR to confirm
  as it stands; a blocking result needs a new ADR for the launcher relay, written at
  [M1-013](M1-013-re-plan-after-spikes.md).

## Notes / references

- Bind explicitly to the server address family; a wildcard dual-stack bind is the pattern the digest
  warns about (gotcha 10), and the sandbox narrows a wildcard bind to loopback if it is ever consulted.
- Do not "fix" a failure by detouring `ws2_32` in the spike: a detour would hide the fact the plan needs
  and would be production code masquerading as a spike.
- Sizing: S (work order has no row; the issue exists only because the milestone list and R3 require the
  measurement).
- Second consumer: the launcher's connect path in
  [launcher.md §9](../launcher.md#9-starting-the-game-and-direct-connect) changes its target to loopback
  if this fails.
