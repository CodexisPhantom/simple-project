# Non-loopback QUIC check from a bot to a server

- Milestone: M3 — Network core
- Labels: owner/dev-b, area/sixm-net, area/sixm-bot, type/test
- Size: S
- Depends on: M1-006, M3-003, M3-008
- Budget: none

## Context

Everything in M3 can pass on loopback while the product is dead on a real network. larp's networking
sandbox limits the **title's** Winsock and WinHTTP imports to loopback
([research/third-party.md § Network sandbox (R3)](../research/third-party.md#network-sandbox-r3)),
and the argument that a mod DLL is unaffected rests on the sandbox being applied only to the title's
import slots (`third_party/larp/crates/larp-loader/src/windows.rs:238-250`, no detour on any networking
DLL). M1-006 verifies that on a running game; this issue verifies the part that M1-006 does not: that
our own stack connects and stays connected across a real interface, from the process shape the DLL
will have (a bot, not a test harness), for long enough to catch an MTU or keep-alive problem.

It also pins the two socket rules that the sandbox makes non-negotiable: bind an explicit
`0.0.0.0:0` or `[::]:0` of the server's address family, never a wildcard dual-stack bind, because the
sandbox narrows a wildcard bind to loopback
([networking.md §2.3](../networking.md#23-the-dlls-own-network-q1)).

## Scope

- `crates/core/net/tests/nonloopback.rs`: a `#[ignore]`d integration test that connects to an address
  given by environment variable, evaluates 60 s of datagrams at 1 % loss, and asserts the socket's
  local address family and bind behaviour.
- The documented two-host procedure (two machines, or two network namespaces on Linux) in the test's
  module doc, including the firewall lines and the pinned fingerprint to expect.
- One recorded run of it, with its transcript attached to the pull request, so the result is evidence
  rather than a claim.
- If the run fails: an ADR proposing the launcher relay, and a follow-up issue for
  `crates/core/net/src/relay.rs` — not code in this issue.

## Out of scope

- The in-game verification under each layer, which is M1-006's and stays there.
- Building the relay (`sixm-net/src/relay.rs`), the launcher's relay task, and the one-hop latency
  change to §9's budget: all gated on an ADR.
- WAN behaviour, NAT traversal, port forwarding and mDNS discovery: none is in the plan for v1 beyond
  a direct connect by address.
- Bandwidth measurement: B6 is sized by arithmetic in
  [networking.md §10](../networking.md#10-bandwidth-per-client) and measured in M9.

## Acceptance criteria

- The `#[ignore]`d test passes against a server on the same LAN over a non-loopback address for 60 s
  with zero dropped datagrams at a configured 1 % simulated loss and a p99 round trip within 5 ms of the
  measured ping (networking tests row 12). The run's transcript is attached.
- The client's socket is bound to an explicit address of the server's family; a test asserts the
  configured bind string, and a wildcard dual-stack bind fails the test's own precondition check.
- A handshake completes across the same interface with the pinned fingerprint from M3-018, so
  certificate verification is exercised off loopback too.
- A run over IPv6 as well as IPv4 is recorded, since the datagram budget is derived from the IPv6
  minimum MTU.
- The test is skipped by default (`#[ignore]`) and named in the pull request when run, so CI stays
  hermetic; a `--include-ignored` invocation is documented in the module doc.
- If the check fails, the failure mode, the layer version and the OS build are recorded and the ADR is
  opened before any relay code is written.

## Notes / references

- This is [networking.md](../networking.md) work order row 12, and it is the only M3 issue that depends
  on M1-006. It sits at the end of the chain on purpose: the server side of M3 must stay independent of
  the M1 spikes so the network chain can run beside the game-adapter chain.
- The larp sandbox is on the **client** side only; a server on Linux is unaffected. A failure here
  therefore points at either our socket code or at the sandbox, and the two-host run with a Linux
  server and a Windows bot separates them.
- Related: [risks.md](../risks.md) R3 and answers-A Q1 for the fallback's cost (one extra hop, two extra
  copies per datagram).
