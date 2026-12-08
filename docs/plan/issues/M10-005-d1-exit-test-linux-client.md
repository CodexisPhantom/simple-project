# D1 exit test on Linux client

- Milestone: M10 — Platforms
- Labels: owner/dev-a, owner/dev-b, area/sixm-telemetry, area/xtask, type/test, status/provisional, platform/linux
- Size: M
- Depends on: M4-012, M10-001, M10-002, M10-003
- Budget: B1 (<= 1 ms per frame), B3 (<= 150 MB)

## Context

D1's exit test, verbatim: **2 real clients + 6 `sixm-bot`s, a 30-minute session at 100 ms simulated
round-trip time, no crash, remote position error ≤ 0.5 m on foot and ≤ 2 m in a vehicle (measured by
comparing the owner's log with the observer's log), a join or leave visible to others within 2 s**
([00-context.md](../../bootstrap/00-context.md) §3, D1). M4-012 built the script and recorded the
Windows run; the M10 exit in [milestones.md](../milestones.md) repeats it "with one client on larp
Proton (UI only if spike 12 allows)".

Nothing new is built here: the run uses the comparison CLI `cargo xtask exit-test`
([observability.md](../observability.md) §6.4), the position log and its comparison
(`crates/core/telemetry/src/position_log/compare.rs`), the bot scenarios in `apps/bot/src/scenario.rs`,
and the network condition simulation from M3-009. This issue is the run, its script variant, and its
record.

## Scope

- A Linux-client variant of M4-012's run script: the server from M10-001's package, one client on
  Windows larp, one client on the Linux larp Proton release, six `sixm-bot`s, 100 ms simulated RTT.
- No new crate module. Any fix the run needs belongs to M10-003 or to a filed issue.
- The record: `exit-test.json`, both `position-*.plog` files, the CEF-free or CEF-on configuration
  actually used, and the machine summary (distro, kernel, Proton version, GPU and driver, layer
  version) in the form [observability.md](../observability.md) §8 defines.
- The `ui.available` assertion for the Linux client, whichever way M10-007 resolves.

## Out of scope

- The Windows D1 run: M4-012 owns it, and this issue only re-runs the same scenario with one client
  moved to Linux.
- Fixing what the run finds (each failure is filed, or fixed by M10-003).
- Load, step-up or player-count measurements (M9).
- A second Linux distribution or a Steam Deck configuration.

## Acceptance criteria

- The D1 exit test, as written in [00-context.md](../../bootstrap/00-context.md) (D1), with one of the
  two real clients on the larp Proton release: 2 real clients + 6 `sixm-bot`s, a 30-minute session at 100 ms simulated round-trip time, no crash, remote position error ≤ 0.5 m on foot and ≤ 2 m in a vehicle (measured by comparing the owner's log with the observer's log), a join or leave visible to others within 2 s.
  The criteria below break it down.
- Scenario held: 2 real clients plus 6 `sixm-bot`s against one `sixm-server` started from the
  M10-001 package, one client on Windows larp and one on the Linux larp Proton release, for 30
  minutes. The server log shows one session per client and no reconnect.
- 100 ms simulated round-trip time applied throughout (M3-009); the session record shows the
  configured latency and loss, and the client logs show no reconnect.
- No crash: no minidump in the dump directory, no crash record file, and both client logs end with a
  clean shutdown line ([observability.md](../observability.md) §3).
- Position error ≤ 0.5 m on foot and ≤ 2 m in a vehicle, measured by comparing the owner's log with
  the observer's log: `cargo xtask exit-test --session <dir>` prints the per-pair table under the
  thresholds and exits 0. The JSON is attached to the issue.
- A join or leave is visible to the others within 2 s: the comparison reports the observed delay per
  event and the maximum is ≤ 2 s. Both directions are checked, the Linux client joining and the
  Windows client joining.
- B1 held on both clients: tick p99 over the run ≤ 1 ms from the `FrameCost` histogram, and the
  criterion benches B1 names in the measurement table of [performance.md](../performance.md) (the
  fake-game steps in `sixm-bot`) stay green in CI. B3 held on the Linux client: extra RAM
  ≤ 150 MB against the same layer without SixM.
- Zero leaked spawn pins at the end of the run, from the pin ledger metric (M2-012).
- UI handled one way and recorded: if M10-007 says shared textures work under Proton, a second run
  adds one resource serving a `ui_page` and reports B2 and B4; if it does not, the run asserts the
  Linux client has `ui.available = false` — no page materialised, `SendNUIMessage` a logged no-op, no
  CEF process in the tree ([ui.md](../ui.md) §9, D10).

## Notes / references

- Spikes that can change this issue: M1-012 (whether a Linux client exists and what it can do),
  M1-011 (a VIctory client would add a third configuration to the run), M1-006 (QUIC under Proton,
  and therefore whether a relay sits in the path), M1-007 and M1-008 (present hook and CEF under
  Proton bound the UI criterion).
- Owner: the frozen table assigns dev-a + dev-b, while the label convention asks for exactly one
  owner label. Both are listed here so the issue is not silently re-owned; the conflict is reported
  to the plan owner rather than resolved in this file.
- Open question: where the recorded run lives. M4-012 owns the Windows record and this issue must not
  invent a second convention; the M10 exit note is the candidate. Read M4-012's file and follow it.
- Open question: whether the Linux client and the Windows client can share one session directory for
  the comparison, since `sessions/<session-id>/` lives under each machine's own state root. The
  comparison CLI takes a session directory; if the two logs sit on two machines they are collected
  into one directory before the run is signed off. Confirm with M4-009's wiring.
