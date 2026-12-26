# Risks

Owners: **dev A** owns the game side (host, game adapter, present and input hooks, UI, launcher);
**dev B** owns the server side (netcode, world, scripting, services, security). Spikes are the M1
spikes in [milestones.md](milestones.md).

| Risk | Impact | Mitigation | Owner | Closed by |
|---|---|---|---|---|
| R1 Present hook under larp | Broken frame pacing or crashes with frame generation; no in-game UI | Function-level detour on the real DXGI implementation, installed lazily, draw on every displayed frame, per-backend fallback ([ADR-0019](decisions/0019-present-hook.md)); answers-A Q2-Q4 | dev A | spike 7 (and 8 for CEF) |
| R2 Entity spawning | No remote players at all: blocks D1 | Polled spawn state machine on the script thread, every constant in build data with confidence, late-pin list, zero-leak metric ([game-adapter.md](game-adapter.md)); answers-A Q10-Q12 | dev A | spike 5 |
| R3 larp network sandbox | Client cannot reach any server | Sandbox only binds the title's imports (`research/third-party.md` § Network sandbox); fallback: loopback relay in the launcher behind `sixm-net`; answers-A Q1 | dev B | closed by spike 6: 1,800 of 1,800 datagrams to a LAN server under larp-amd, ReVictory and vodka-rdna; larp itself not measured ([networking.md](networking.md) §2.3) |
| R4 Game entity limits | Remote entities fail to spawn or pop in crowds | Interest management sends the nearest N, N per build in build data; the goal is 64 or more ([networking.md](networking.md)) | dev B (sync), dev A (measure N) | spike 5 measures limits; M9 tunes |
| R5 Legal | Takedown or player bans | Never touch online services; ship no game assets or layer files; launcher uses the user's installed layer ([ADR-0011](decisions/0011-delivery-launcher.md)). Single exception to "do not touch the layer's install": removing a proven stale SixM DLL from a layer mods folder, only on explicit user confirmation ([launcher.md](launcher.md)) | both | ongoing review; no spike |
| R6 Linux client | No Linux players | Linux client is M10 and never blocks the MVP; a native client for PengVIn first ([ADR-0042](decisions/0042-native-client-for-pengvin.md)), and pages on Linux are wanted (#538) | dev A | spike 12 |
| R7 CEF inside a layer-run game | UI unusable, crashes, or CEF DLLs loaded as mods | CEF under `%LOCALAPPDATA%\SixM\cef\`, loaded by full path, lazy start ([ui.md](ui.md)) | dev A | spike 8 |
| R8 Game build churn | Every game update breaks SixM | Build data per build, discovery by CodeView record, build id independent of layer patches ([ADR-0022](decisions/0022-build-identity.md)), build-diff tool in `xtask` | dev A | spike 2 (identity); M2 (diff tool) |
| R9 Lua sandbox escape | Code execution on players' machines from a malicious server | Luau, no bytecode, latest release, capability checks, fuzzed host functions ([ADR-0038](decisions/0038-luau.md), [security.md](security.md)); wasmtime Later | dev B | spike 10 (sandbox in DLL); M6 fuzzing |

Added by session B:

| Risk | Impact | Mitigation | Owner | Closed by |
|---|---|---|---|---|
| R10 Detours on stable Rust | No hooks at all | `retour::RawDetour` only; fallback in-house detour with `iced-x86` ([ADR-0023](decisions/0023-detours.md)) | dev A | spikes 1, 3, 12 |
| R11 Natives without fibers | Spawn natives misbehave off a fiber | Confine a fiber to `sixm-gta6` if needed ([ADR-0021](decisions/0021-tick-without-fibers.md)) | dev A | spike 5 |
| R12 VIctory mods loader | VIctory unsupported for the inspected release; V1.3/V1.4 unresolved | VIctory is second priority; spike 11 inspected the released `victory.exe` (`victory 0.6.0` / ReVIctory v0.6.0) and found no mods loader/path, so that build is listed as detected, unsupported; the V1.3/V1.4 `victory-amd.exe` build was not available/inspected and its loader/mods path is `to measure`; no DLL planting (answers-A Q5) | dev A | carried to M10-004 (2026-12-19): resolve the uninspected V1.3/V1.4 build; spike 11 closed only the inspected `victory 0.6.0` verdict |
| R13 Maintainer bus factor / root key loss | Releases stop, or a lost/compromised root key cannot be rotated: the launcher pins the root public key ([ADR-0027](decisions/0027-release-signing.md)) | Root key offline on two maintainers' hardware tokens, never on CI; 90-day release key with root-signed revocation; governance and succession rules in [GOVERNANCE.md](../../GOVERNANCE.md) (M0-012, issue #12); a lost holder is replaced while the other still acts | both | M0-012; M8 (release ceremony) |
| R14 Compromised or license-incompatible dependency | Malicious or vulnerable build scripts run on dev/CI machines and ship into players' processes; a crate under the GPL breaks the license ([ADR-0040](decisions/0040-noncommercial-license.md)) | `cargo deny` (licenses, RUSTSEC advisories, bans, sources) per pull request and `cargo audit` weekly; committed `Cargo.lock` built with `--locked`; dependency review rule ([ADR-0029](decisions/0029-supply-chain.md), M0-011) | dev B | M0-011; ongoing |
