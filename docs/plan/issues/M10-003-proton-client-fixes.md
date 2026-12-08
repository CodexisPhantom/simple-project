# Client fixes under Proton from spike 12

- Milestone: M10 — Platforms
- Labels: owner/dev-a, area/sixm-host, area/sixm-gta6, type/feature, status/provisional, platform/linux
- Size: M
- Depends on: M1-012, M2-004
- Budget: B1 (<= 1 ms per frame), B2 (<= 0.05 ms per present), B7 (<= 1 µs per tick carrier call)

## Context

Spike 12 repeats spikes 1, 4, 6 and 7 under larp's Proton release ([milestones.md](../milestones.md)
M1, [answers-A](../../bootstrap/answers-A.md) Q6). Under Proton, DXGI and D3D12 come from
vkd3d-proton, so "the code we detour is different code with the same COM interfaces"; the
frame-generation path is Streamline (`third_party/larp/crates/larp-gpu/src/slfg.rs`).

So the spike produces a list of what breaks and this issue fixes it. The list is not known when the
issue is written, which is why the issue is provisional and why its acceptance is written against
"every item in the spike's result table", not against a fixed set of changes. The risks it answers
are R6 (Linux client) and R10 (detours on stable Rust, under Wine).

The one item already foreseeable from the plan: `%LOCALAPPDATA%` may not resolve inside the prefix,
and the P7 row of [observability.md](../observability.md) already prescribes the fallback — the DLL
takes its log root from an environment variable the Linux launcher sets, and §2.3 becomes
platform-conditional.

## Scope

- `crates/adapters/host/src/profile.rs`: the Proton variant of the larp profile — present target per
  backend, module-name hints, and the layer specifics [game-adapter.md](../game-adapter.md) §4 puts
  in a profile rather than in layer data.
- `crates/adapters/host/src/detour.rs` and `crates/adapters/host/src/present.rs`: whatever spike 12
  reports about `retour::RawDetour` under Wine and about the present detour on vkd3d-proton,
  including the per-backend fallback to the outermost swap chain
  ([ADR-0023](../decisions/0023-detours.md), [ADR-0019](../decisions/0019-present-hook.md)).
- `crates/adapters/host/src/attach.rs` and `crates/core/telemetry/src/paths.rs`: the
  platform-conditional log root of observability §2.3 and its P7 fallback.
- `crates/adapters/gta6/src/image.rs` and `crates/adapters/gta6/src/raw/mod.rs`: discovery and the
  dump writer under Wine, limited to what the spike found.
- If the spike's QUIC result needs a transport change, it lands in `crates/core/net` where the
  transport lives, in the same pull request only when it is small; a relay is R3's fallback and not
  this issue.

## Out of scope

- CEF and in-game UI under Proton (M10-007).
- The launcher side of the prefix (M10-002).
- A native Linux client: there is none, the client DLL stays `x86_64-pc-windows-msvc`.
- Fixing anything the D1 run finds that the spike did not (M10-005 files it).
- The in-house detour on `iced-x86` unless ADR-0023 is amended by the spike.

## Acceptance criteria

- The spike 12 result table is reproduced in the pull request with one row per item, and every row
  ends in either a fix with a regression test or an entry in the Linux "known limitations" list in
  [launcher.md](../launcher.md) §12. A row with neither fails the issue.
- Under the Proton release the client initialises and reaches `phase = in_game` with
  `loader_state = initialised`: launcher log and status file quoted
  ([observability.md](../observability.md) §4).
- In game on Linux, the carrier runs about once per frame at 60 Hz and the client tick body's p99
  over a 60 s window is within B1, read from the `FrameCost` histogram (observability §5.2).
  `crates/adapters/host/benches/tick_fast_path.rs` stays within B7 on the Windows CI runner; on
  Linux the same number comes from the in-game counter, because the hook needs a real process.
- The present hook holds B2 on vkd3d-proton: our draw timed around the detour is ≤ 0.05 ms per
  present, and PresentMon's p50/p99 are within noise of the no-hook baseline using spike 7's method,
  on the frame-generation path the spike identified.
- QUIC reaches a `sixm-server` from inside the prefix and the session survives 10 minutes with no
  reconnect loop, shown by the session counters and the client log.
- The Proton configuration runs one full connect/disconnect cycle in game with no crash record and
  no minidump in the dump directory.
- `cargo clippy --workspace --all-targets -- -D warnings`, `cargo xtask layering` and
  `cargo fmt --all --check` are green on the Linux runner, which is D13's guarantee that the
  Windows-only crates still compile to empty there.

## Notes / references

- Spikes that can change this issue: M1-012 (its result list is the scope), M1-006 (outbound QUIC
  from the DLL under each layer, and under Proton), M1-007 (present hook with each frame-generation
  backend).
- Open question: whether the Proton run gets its own host profile (`larp-proton`) or a flag on
  `larp`. [game-adapter.md](../game-adapter.md) §4 keeps one profile per layer and Proton is the
  same layer run differently; layering rule 4 says a new layer is a new profile. Spike 12 informs
  it, M2-004's table decides it, and this issue follows that decision instead of inventing a third
  shape.
- Open question: whether the environment variable of observability P7 is even usable if spike 12
  finds environment variables do not survive the release's wrapper. Then the log root has to come
  from a file the launcher writes beside the launch file, and both documents change together.
- B1, B2 and B7 are measured in game here. A criterion bench cannot reproduce Wine, so CI only keeps
  the benches compiling on Linux.
- Related: R6 and R10 in [risks.md](../risks.md); the spike's own write-up lives in the document it
  owns, and this issue does not repeat it.
