# Spike 12: spikes 1, 4, 6, 7 under larp Proton

- Milestone: M1 — Research spikes
- Labels: owner/dev-a, area/sixm-host, type/spike, platform/linux
- Size: M
- Depends on: M1-001, M1-004, M1-006, M1-007, M1-008
- Budget: B2 (≤ 0.05 ms per present), B7 (≤ 1 µs per carrier call)

## Context

The Linux client is M10 and never blocks the MVP, but two design positions depend on this run and are
expensive to discover late: that the function-level present hook still applies when DXGI/D3D12 come from
vkd3d-proton, and that CEF's shared textures work under Wine. Q6 of
[answers-A.md](../../bootstrap/answers-A.md) answers "expected for the loader and quinn, unknown for the
present hook and CEF", and says plainly that if shared textures fail, Linux ships without UI pages rather
than gaining a CPU-copy path. Under Proton, Streamline is the frame-generation path
(`third_party/larp/crates/larp-gpu/src/slf.rs:1-5` in the digest) and wine is detected through
`ntdll!wine_get_version`, which flips several layer defaults
(`third_party/larp/crates/larp-gpu/src/host.rs:14185-14195`).

## Scope

- Re-run the *existing* spike builds of 1, 4, 6, 7 and 8 inside the larp `-linux-proton` release's prefix,
  with no new code paths: the same `sixm-client.dll`, the same benches where they can run, the same probe
  scripts.
- A record of where `%LOCALAPPDATA%` resolves inside the prefix, and therefore where the log, status and
  dump roots land ([observability.md §2.3](../observability.md#23-files-rotation-retention)).
- A record of the Proton launch plumbing needed to get the DLL loaded, so
  [launcher.md §12](../launcher.md#12-linux-m10) and [M10-002](../milestones.md#m10--platforms) start from
  facts.
- A record of CEF under Proton: whether `CefInitialize` works with `multi_threaded_message_loop = 1`,
  whether Chromium's sandbox starts (and whether `no_sandbox` is required), whether shared textures reach
  the vkd3d-proton device, and where a refresh token could be stored without DPAPI.

## Out of scope

- Any Linux fix, launcher work, packaging or systemd unit: M10.
- A CPU-copy UI path for Linux: rejected by D10; the outcome is "no UI on Linux v1" if it fails.
- The server on Linux: separate and unaffected (M10-001).
- Supporting a second Proton version or a distro matrix: one documented configuration is the deliverable.

## Acceptance criteria

- Proton run of spike 1: the DLL loads from the prefix's `%LOCALAPPDATA%\larp\mods`, logs to a path the
  record names, writes the status file, and an induced crash writes both record and dump (or states why
  it cannot). Recorded in [observability.md §2.3](../observability.md#23-files-rotation-retention) and
  §3, with the resolved path mapping.
- Proton run of spike 4: native calls and cell counts behave as on Windows; any difference is written
  into [game-adapter.md §9](../game-adapter.md#9-invoker) as a Proton note.
- Proton run of spike 6: outbound QUIC from the DLL succeeds, with the layer's sandbox handling the
  datagram path the same way; recorded in [networking.md §2.3](../networking.md#23-the-dlls-own-network-q1)
  as a Proton row, or the failure written in as a Linux-specific limitation.
- Proton run of spike 7: the present hook draws with Streamline frame generation on and off, and the
  PresentMon-equivalent frame-time comparison is recorded in [ui.md §9](../ui.md#9-developer-tools-and-proton)
  and against B2. The **carrier fast path** is re-measured on the Proton build and recorded against B7;
  a value materially above the Windows one restates B7 as platform-conditional.
- Proton run of spike 8's checks: shared texture open on the vkd3d-proton device, `CefInitialize` under
  Wine, sandbox verdict, and the refresh-token storage question answered in
  [security.md §7](../security.md#7-spike-dependencies). Each is recorded as works / does not work, with
  the failing call named.
- Written result: a "Spike 12 result" subsection in [ui.md §9](../ui.md#9-developer-tools-and-proton),
  [launcher.md §12](../launcher.md#12-linux-m10), [networking.md §2.3](../networking.md#23-the-dlls-own-network-q1),
  [observability.md §2.3](../observability.md#23-files-rotation-retention) and the Proton note in
  [game-adapter.md §3](../game-adapter.md#3-entering-the-process), with the one supported configuration
  named (Proton version, driver notes, the flags the release requires). It states explicitly whether the
  Linux client ships with UI pages in v1. Answers Q6 and confirms or amends
  [ADR-0019](../decisions/0019-present-hook.md) (Proton fallback),
  [ADR-0023](../decisions/0023-detours.md) (detours under Wine) and
  [ADR-0013](../decisions/0013-platforms.md), and R6 in [risks.md](../risks.md) is closed or carried.

## Notes / references

- Radv needs `LARP_PIPELINE_BLOBS=0`; without DXR, larp exits with code 78; Wine's stub
  `d3dcompiler_47.dll` gives a black world ([third-party.md § Proton](../research/third-party.md#proton-r6)).
  Name the working combination in the result instead of a range of attempts.
- The CEF half of this spike is [ui.md work order row 19](../ui.md#5-work-order); it repeats spike 8's
  checks, it does not redesign them.
- Do not spend this spike making Proton work in general: one configuration, recorded, and the rest is
  M10-003's problem.
- Owner label: dev-a, but the QUIC row is dev B's result from
  [M1-006](M1-006-outbound-quic-from-the-dll.md) repeated; record it here rather than re-opening that
  issue.
