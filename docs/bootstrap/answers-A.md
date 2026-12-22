# Answers to session A's open questions

Answers to `docs/plan/research/third-party.md` § Open questions. Each answer is a **design position**
derived from the digest and the locked decisions, plus the spike that must confirm it and what
changes if the spike says otherwise. Nothing here is a measured fact. Sessions B and C treat these
as the owner's answers (B §0.3).

Principles applied throughout: never guess at runtime (D12), never resume after a fault in game
memory, keep everything build-specific in build data, keep every third-party quirk inside an
adapter (layering rules 2 and 3), touch no layer's install and plant no DLLs (D2, R5).

## Q1 (R3): does our DLL's network traffic pass larp's sandbox?

**Answer: yes, confirmed by M1 spike 6 on larp-amd, ReVictory and vodka-rdna.** The filter is an `HleModule` consulted only
when larp binds the *title's* import slots (`third_party/larp/crates/larp-loader/src/windows.rs:238-250`);
there is no detour on the system networking DLLs (`crates/larp-loader/src/detour.rs:1-26`). Our DLL is
loaded with `LoadLibraryW`, so its `ws2_32` imports (through `std::net::UdpSocket` under quinn)
resolve to the system DLL. larp-amd and ReVictory have the identical `net.rs`.

- Client sockets bind an explicit `0.0.0.0:0` / `[::]:0` of the family of the server address, never
  rely on a wildcard dual-stack bind (gotcha 10 is title-only, but costs nothing to avoid).
- Spike 6 exit: a QUIC handshake and 60 s of datagrams to a non-loopback server, on larp, larp-amd
  and ReVictory. Met on larp-amd and ReVictory on 2026-12-22 with 1,800 of 1,800 datagrams
  echoed. larp is not measured: it does not stay up on the test machine, with or without our DLL
  ([networking.md](../plan/networking.md) §2.3).
- **If no:** the client DLL talks to a relay in the launcher process over loopback (allowed by the
  policy), behind the same `sixm-net` transport trait. ADR required; adds one hop of latency.

## Q2-Q4 (R1): present hook

**Position (ADR-0019): hook the real DXGI implementation, not any owner's vtable, and draw on every
displayed frame.**

- **Which vtable (Q2).** All four owners (plain DXGI, Streamline, XeSS-FG proxy, FSR-FG proxy) end
  in a real `dxgi.dll` swap chain whose `Present`/`Present1` displays every frame, generated or not
  (`third_party/larp/crates/larp-gpu/src/slfg.rs:737-752`, `third_party/larp-amd/crates/larp-gpu/src/host.rs:13764-13781`).
  We detour the *code* of `dxgi.dll`'s `CreateSwapChainForHwnd`, `Present`, `Present1`,
  `ResizeBuffers`, `ResizeBuffers1` (one detour per function, shared by every object of that
  class), never patch a per-object vtable. On each real swap-chain creation we record
  `(swap chain, command queue, hwnd)`; we ignore swap chains whose hwnd is not the game window.
- **Generated frames (Q3).** Draw the UI on every displayed frame, after frame generation, at the
  innermost real `Present`. The UI is then never interpolated (no smearing) and its frame rate is
  decoupled from the game's. Cost is one textured-quad composite per present; the CPU part must be
  <= 0.05 ms per present (initial, measured in spike 7). The UI content itself still repaints at its
  own capped rate (D10). larp/ReVictory overlays are already in the back buffer
  (`third_party/ReVictory-RDNA3/crates/larp-gpu/src/overlay.rs:1-15`); ours goes on top.
- **Thread safety (Q2).** Present can run on the title's present thread or on `larp-frame-pacer`
  (`third_party/larp/crates/larp-gpu/src/dlssfg.rs:1455-1463`) or a vendor thread. The hook holds
  per-swap-chain state behind a mutex (uncontended in the common case), reads the latest UI frame
  through a lock-free single-slot handoff, never blocks on the UI or game thread, and always calls
  the original `Present` even if our draw fails.
- **When to install (Q4).** The `DllMain` of `sixm-client` only spawns a worker thread (loader lock,
  gotcha 1). The worker detours the `dxgi.dll` swap-chain-creation function immediately, before any
  device exists, and installs the `Present` detours from the first real swap chain it sees. We
  **never create a D3D12 device or a dummy swap chain ourselves** before the layer does: a device
  created early could fix the process to the system D3D12 runtime before ReVictory's bundled Agility
  SDK is selected (`third_party/ReVictory-RDNA3/apps/larp/src/agility.rs:1-60`). Swap-chain
  re-creation and `ResizeBuffers` (`third_party/larp/crates/larp-gpu/src/host.rs:17019-17086`) drop
  and rebuild our per-swap-chain resources.
- Spike 7 exit: the quad draws with each FG backend on, and the PresentMon frame-time histogram
  (p50, p99) differs from the no-hook baseline by less than measurement noise.
- **If the innermost hook breaks a backend:** fall back, for that backend only, to hooking the
  outermost swap chain (draw on real frames before FG); the host profile records which. ADR update.

## Q5 (D2): where does released victory-bogdy load mods from?

**Position: no loader in the inspected `victory 0.6.0` / ReVIctory v0.6.0 release; VIctory stays
unsupported for that build (M1 spike 11, 2026-12-19). The released V1.3/V1.4 build
(`victory-amd.exe`) was not available/inspected: its loader and mods path are `to measure`, and R12
is carried to M10-004.**
The vendored source has no loader and refuses host DLLs outside System32
(`third_party/victory-bogdy/runtime/crates/victory-hle/src/host.rs:103`, `:133`). Spike 11 inspected
the released `victory.exe` (`victory --version` -> `victory 0.6.0` / ReVIctory v0.6.0, SHA-256
`59D62E80439061B1A7B0CFFEFBE85A118B4F87A31B73857CD6F49D5EA57C2A15`, 111,542,272 bytes, only icon
resources and no PE version resource): its file set has no `victory.toml` and no `mods\` folder,
the binary contains no `mods` loader/path, `victory.exe config` resolves cache/data to
`%LOCALAPPDATA%\revictory`, and the only `LoadLibrary*` imports serve its known dependency/title
binding with host pass-through refused outside System32 (the policy-refusal string is present).
VIctory is supported only through a loader the layer itself provides; we never plant a proxy DLL or
inject with `CreateRemoteThread` (both defeat the layer's own anti-planting rule and look like cheat
tooling). The launcher lists the inspected VIctory release as detected but unsupported. M10-004
records that verdict for `victory 0.6.0` and stays the place where the uninspected V1.3/V1.4
(`victory-amd.exe`) build is measured and R12 is resolved.

## Q6 (R6): does it all work under Proton?

**Position: expected for the loader and quinn, unknown for the present hook and CEF; Linux client is
M10 and never blocks the MVP.** The loader is plain `LoadLibraryW`; quinn uses std UDP over Wine's
ws2_32. Under Proton, DXGI/D3D12 come from vkd3d-proton, so the code we detour is different code
with the same COM interfaces; the function-level detour still applies. Streamline is the FG path
under Proton (`third_party/larp/crates/larp-gpu/src/slfg.rs:1-5`). M1 spike 12 runs spikes 1, 4, 6
and 7 under the larp Proton release. **If shared textures do not work under Proton**, the UI on
Linux is cut from v1 (the client runs without UI pages there); no CPU-copy path is added to the core
UI design (D10).

## Q7-Q10 (M1): tick, invoker, faults, fibers

**Q7 tick carrier (ADR-0021).** Keep ViceHook's carrier, the handler of `PLAYER_PED_ID`, as the
initial one, proven on 1.0.2.1 (`third_party/vicehook/src/core.cpp:629-635`). The carrier's native id
is a **build data field**, not code. The detour fast path (one atomic frame-count compare, then the
original) must cost <= 1 µs per call; SixM work runs once per game frame (gated on `GET_FRAME_COUNT`,
`core.cpp:406-410`) and only drains SPSC queues and runs a bounded batch of native calls with a time
budget inside the D15 1 ms. Spike 3 counts carrier calls per frame, the fast-path cost, and whether
the carrier still fires in menus, pause and loading screens. If not, a different carrier goes into
build data.

**Q8 `retc = 4`.** Not explained by the source. The invoker reproduces ViceHook exactly (return
buffer of 32 zeroed cells, `retc = 4`, `third_party/vicehook/src/core.cpp:729`) and spike 4 tests
natives that return 1 cell, a `Vector3` (2 cells) and an entity (2 cells), then varies `retc`.
The return cell count of each native we use is recorded in build data.

**Q9 SEH replacement (ADR-0020).** Prevent faults, do not catch them. `sixm-gta6` reads game memory
only through a `memory` module that bounds-checks against the image range or a region confirmed by
`VirtualQuery` (cached per region), and calls natives only with argument counts from build data and
entity handles checked with `DOES_ENTITY_EXIST` first. `IsBadReadPtr` is rejected (racy, eats guard
pages). A vectored exception handler only writes the minidump and log, then lets the process crash;
we never resume after an access violation in game code, because the game state is then unknown.
C shims for SEH (`microseh`-style crates) are rejected by D3.

**Q10 fibers (ADR-0021).** No OS fibers in SixM. Scripts yield through Lua coroutines (`Wait`,
D17); multi-frame game work (spawning) is a polled state machine advanced once per tick. All native
calls run synchronously inside the carrier detour, on the game's script thread, so TLS (`gs:[0x58]`,
`third_party/vicehook/docs/SPAWNING.md:33`) is the game's own and is re-read on every call, never
cached across ticks. Spike 5 confirms that `VI_CREATE_*_ASYNC` works when called from the carrier
without a fiber. **If it needs a fiber**, the fiber is confined to `sixm-gta6`, created and resumed
only on the carrier thread, and the ADR is updated.

## Q11-Q12 (R2): spawning

**Q11.** No constant is treated as stable. Every address, offset, type hash, cell layout and the
`-15793149` / `+0x08` constants (`third_party/vicehook/src/spawn.cpp`) go into build data with a
`confidence` field (`verified` after spike 5, otherwise `reference`). The model flow always uses
`REQUEST_MODEL` then waits for `HAS_MODEL_LOADED` (the FiveM pattern; harmless if unneeded); spike 5
measures whether it is required and the spawn latency, which feeds the D1 2 s join budget.

**Q12.** A leaked pin is not accepted silently. After the timeout (300 frames initial), the task
moves to a "late" list polled every 30 frames; if it completes, it is unpinned and the entity deleted
if no longer wanted. Leaked pins are a metric in the in-game counters, and the D1 exit test asserts
zero leaked pins over the 30-minute session. Spawns are rate-limited per tick to keep the number in
flight bounded.

## Q13-Q14 (M1): discovery and detours

**Q13 (ADR-0022).** Select the game module by its CodeView record (`RSDS` PDB name suffix
`game_scarlett_master.pdb`), which does not depend on the layer's module naming; the 64 MiB size is a
sanity check, not a selector, and name prefixes are optional hints in the host profile. **Build
identity:** D12 says "PE timestamp plus a hash of the image". The mapped `.text` is patched by the
layer (`third_party/larp/crates/larp-loader/src/detour.rs:1-26`), so hashing it is unstable. The
"image hash" is defined as SHA-256 of the PE headers plus the CodeView GUID and age, which identify a
build exactly and are never patched. Whether discovery and the hash agree across larp, larp-amd
and ReVictory in game is pending in-game verification.

**Spike 2 status (pending in-game verification).** The spike 2 report claims that on the 1.0.2.1
title under larp, larp-amd and ReVictory the CodeView selector matched one candidate on every
layer, all mapped as `larp-image-b99f876b74d4a77f.dll` (184,995,840 bytes), and all three computed
the same `BuildId` `1794606036-7e4cf638cd8febe3` (timestamp `1794606036`, normalized headers
SHA-256 `7e4cf638…`, CodeView GUID `ba12692a…`, age 1), and that unknown-build refusal was checked
in game (one error line, no detour, status `unsupported_build`). No committed evidence backs these
claims and they could not be reproduced in this environment; they are kept as provisional
reference values in `data/builds/1794606036-7e4cf638cd8febe3.toml` pending in-game verification.
Offline, the
header normalization design is justified by larp's prepare source
(`third_party/vodka/crates/larp-loader/src/prepare.rs:52-84`) for six header fields plus the
Windows loader's relocated `ImageBase`, and covered by
`identity::tests::headers_hash_ignores_loader_and_prepare_patches`; the loader refusal path is
covered by `build_data::tests::embedded_lookup_refuses_an_unknown_build`.

**Q14 (ADR-0023).** Use `retour`'s `RawDetour` only (function pointers, trampoline kept in a
`OnceLock`); no `static_detour!` macro, so no nightly features. We do not need ViceHook's kernelbase
`GetModuleFileName` detour (it served `.asi` plugin loading, which SixM does not do). Spike 1/3 build
on the pinned stable toolchain and detour the carrier under larp; spike 12 repeats it under Proton.
Spike 1 (local Windows harness, 2026-12-16) confirmed `RawDetour` builds and fires on the pinned
stable toolchain against a harmless imported function; the carrier under larp and the Proton run
remain spikes 3 and 12.
**If `retour` fails:** a small in-house x64 detour in `sixm-host` using `iced-x86` for instruction
decoding (pure Rust), behind the same `detour` module API.

## Q15 (M5): stale SixM DLL shadowing ours

**Position: detect in the launcher and in the DLL.**
- The launcher scans all three larp folders for the detected layer (`<root>\mods`, `<exe-dir>\mods`,
  `%LOCALAPPDATA%\larp\mods`, `third_party/larp/apps/larp/src/mods.rs:370-382`) for any file whose
  lowercased name matches ours, and any DLL whose PE version resource names SixM. A copy in an
  earlier folder blocks Play with a dialog showing path and version, offering to remove it (with
  confirmation). The shipped file name is fixed: `sixm-client.dll`.
- The DLL logs its full path and version at start and writes them to a small status file that the
  launcher reads after start; a mismatch with what the launcher installed is reported.
- A per-process named mutex lets only the first SixM DLL initialise; a second copy (for example a
  renamed one, which dedup by name does not catch) logs and stays inert (Kerosene's lesson,
  `third_party/Kerosene/src/instance.cpp:10-14`).
- The server rejects a client whose protocol version differs (networking.md), so a stale DLL fails
  loudly at connect, never silently.

## Conflicts with `00-context.md` settled here

- Cells are 8 bytes; entities and vectors take two (`third_party/vicehook/sdk/inc/types.h:1-9`).
  Docs use this; `00-context.md` §2/§5.4 rule 2 wording ("16-byte cell layout") is read as "the
  cell layout".
- `LARP_HOST_NAME` applies only during the load window and larp-amd lacks it; SixM does not depend
  on it.
- D12 "hash of the image" is defined as in Q13.
