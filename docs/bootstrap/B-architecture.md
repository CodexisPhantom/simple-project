# SixM — Session B: plan documents and decision records

> Paste this into a fresh agent session at the repository root, after session A is merged.
> No code is written in this session.

## 0. Role and inputs

You are the lead architect of SixM. Read these in full before writing anything:
1. `docs/bootstrap/00-context.md`: locked decisions D1–D18, risks R1–R9, crate map, rules, glossary.
2. `docs/plan/research/third-party.md`: the digest from session A. Cite it, or the `third_party`
   paths it cites. Open `third_party/` files only to settle a question the digest leaves open.
3. `docs/bootstrap/answers-A.md` if it exists: the owner's answers to session A's open questions.
   They override any assumption you would make.

Write one subagent brief per subsystem document (networking, scripting, ui, launcher, services,
game-adapter, security, observability), run them in parallel, and write `README.md`,
`architecture.md`, `performance.md`, `risks.md`, `milestones.md` and the ADRs yourself. Each brief
contains: the paths to read above, the section of this prompt for that document, the
implementation-plan format in §1b, and "done" = every heading of §1b filled with no guess
presented as fact. Check every result against `00-context.md` before writing it to the repo.

Work on a branch `bootstrap/plan` from `dev`. Do not push.

## 1. Files to write

```
docs/plan/
  README.md          vision, goals, non-goals, full glossary (extend 00-context §6)
  architecture.md    repository tree, crate table, crate conventions and layering rules (from
                     00-context §5, expanded with the reason for each rule); Mermaid diagrams; one client frame and one server tick,
                     step by step; threading model; where each budget from D15 is spent
  performance.md     D15 budgets (client frame, client RAM, server tick, bandwidth per client),
                     how each one is measured (benchmark, in-game counter, load test), and the
                     method M9 uses to find and publish max players per process
  security.md        threat model (malicious client, malicious server, malicious resource,
                     compromised central service) and the D7/D9 controls for each
  networking.md      transport (D16), message classes, tick and snapshot rates, bit-packing and
                     quantization, ownership model (D6), interest management (R4), bandwidth
                     budget per client with the arithmetic shown, protocol version and
                     client/server compatibility policy
  scripting.md       mlua host (D5): Lua states per resource, sandbox, CPU and memory limits; WIT
                     layout and the generator (mlua glue, LuaLS stubs, docs); capability model;
                     the FiveM concepts kept (D17) with a table "FiveM name -> SixM name ->
                     difference and why"; the developer-experience features (D18); how the later
                     wasmtime host plugs in on the same WIT API
  ui.md              CEF UI (D10): off-screen rendering with shared textures, compositing in the
                     present hook, one browser with one isolated frame per resource, input routing
                     and focus, the script <-> UI message bridge (FiveM pattern, typed), lazy
                     start, install layout outside the mods folder (R7)
  fivem-baseline.md  FiveM's figures on GTA V for the metrics we compare (players per process,
                     server CPU per player per tick, bandwidth per player, client frame cost and
                     RAM, NUI memory, Lua call overhead), each with its source; unsourced
                     figures are marked "to measure"; M9 compares against this file
  launcher.md        layer detection (larp, forks, VIctory), install into the mods folder (D2),
                     version checks, update channel, direct connect, log and crash-dump export
  services.md        own accounts (D8), license keys and developer mode (D9), master list and
                     heartbeat, offline/LAN mode, what a fork can and cannot bypass
  game-adapter.md    how sixm-host and sixm-gta6 work: image discovery, build identification
                     (D12), build data format (TOML schema), native table scan, invoker, script
                     thread, async spawn tasks (R2), present and input hooks
  observability.md   tracing setup, client minidumps written next to the logs, log export from the
                     launcher, a netcode record/replay format that sixm-bot can replay
  risks.md           R1–R9: impact, mitigation, owner (dev A / dev B), and the spike that closes it
  milestones.md      every milestone: goal, testable exit criteria, dependencies, and the
                     list of issue titles for M0–M10 (session C writes the issue files)
  decisions/         ADR-0001 … one per decision D1–D18, plus any you add
```

## 1b. Implementation plan in every subsystem document

Each subsystem document (networking, scripting, ui, launcher, services, game-adapter, security,
observability) ends with `## Implementation plan`, detailed enough that session C can cut issues
from it without redesigning anything:

1. **Crates and modules**: the module tree of each crate (file paths under `src/`), following the
   conventions in `00-context.md` §5.3, and what each module owns. Use glossary nouns as names.
2. **Public interfaces**: Rust signatures for the main traits, types and functions (no bodies),
   and the WIT interfaces for the scripting API.
3. **Data**: key structures with field types, sizes in bytes where they matter (wire messages,
   per-entity state), and file formats (manifests, build data, config) with an example.
4. **Flows**: step-by-step sequences for the main cases and their failure cases (for example:
   connect, spawn a remote player, enter a vehicle, start a resource, a UI message round trip).
5. **Work order**: numbered steps, each mapped to a milestone and small enough to become one or
   two issues of size S or M.
6. **Tests**: unit, integration, `sixm-bot`, and in-game checks for each step; benchmarks with
   their D15 budget.
7. **Spike dependencies**: "depends on M1 spike N; if the result is X, change Y". Mark every part
   that a spike can invalidate.

ADR format: `# ADR-NNNN: <title>`, then Status (Accepted) / Context / Decision / Consequences /
Alternatives rejected (one line each). Each ADR cites its sources.

## 2. Milestones (refine the order and exit criteria; do not drop content)

- **M0 — Foundation**: workspace, CI, layering check, logging, config, error conventions, issue and
  ADR templates.
- **M1 — Research spikes** (all done before M2 code). Each spike ends with a section added to the
  relevant `docs/plan/*.md`, and an ADR if a decision follows. Spikes produce throwaway code only.
  1. A Rust DLL loaded by larp from `%LOCALAPPDATA%\larp\mods`, with logging and a minidump on crash.
  2. Find the game image and scan the native table in Rust.
  3. Run code on a game script thread every tick.
  4. Call a simple native (player position).
  5. Spawn and delete a ped and a vehicle (R2).
  6. Outbound QUIC from the DLL under larp (R3).
  7. DXGI present hook next to larp's frame generation; draw one textured quad with no
     frame-pacing regression (R1).
  8. CEF in the game (R7): helper processes started from a SixM folder, a test page rendered
     off-screen with shared textures and composited in the present hook; measure frame cost and
     RAM against D15. Depends on spike 7.
  9. Input hook: capture and release keyboard and mouse for the UI.
  10. mlua inside the client DLL: a Lua state with the D5 sandbox, the memory cap and the
      instruction hook, run on the script thread every tick; measure the cost per call.
  11. Loader differences in the larp forks and VIctory.
  12. The larp Proton release on Linux with our DLL (R6).
- **M2 — Game API + GTA VI adapter (1.0.2.1)**: `sixm-game-api` traits; build data format and
  loader; native invoker; reading player state (position, heading, velocity, movement and
  animation state, vehicle state); spawn, delete and move remote peds and vehicles; input and tick.
- **M3 — Network core**: proto and versioning, quinn transport, handshake, sessions, server
  skeleton with a fixed tick, `sixm-bot`, dev auth mode (no central services, 8 players).
- **M4 — Sync v1 = MVP (D1)**: replicate player peds and vehicles, ownership and validation,
  interpolation, entering and leaving vehicles, join and leave. Exit: the D1 exit test, recorded.
- **M5 — Launcher v1**: Slint app, layer detection, DLL install and update, direct connect, log
  and crash-dump export.
- **M6 — Scripting v1**: mlua host, first WIT API (resources, events, exports, commands,
  players, entities, timers, state bags, convars), the generator, resource manifest and lifecycle,
  server side then client side, hot reload, error traces, the profiler, the `sixm` CLI. The
  debugger and headless resource tests may move to a later milestone if the plan needs it.
- **M7 — UI v1**: `sixm-ui-cef`, the script <-> UI bridge, UI pages provided by resources, focus
  and input routing, lazy start, install layout.
- **M8 — Central services**: own accounts, license keys and developer mode, master list,
  heartbeat, server browser in the launcher.
- **M9 — Scale**: data-oriented world, spatial interest management, bandwidth budgets, load tests
  with `sixm-bot` that step up until a D15 budget breaks; publish the curve (players vs tick time
  vs bandwidth vs RAM) next to `fivem-baseline.md`; profile and fix the top costs.
- **M10 — Platforms**: Linux server packaging, Linux client through Proton (depends on M1 spike
  12), the VIctory host profile.
- **Later** (placeholder milestones, no issues): everything in D14.

## 3. Rules

- Every number (budget, rate, size) shows how it was derived, or is marked "initial, tune in Mx".
- Every unknown becomes an open question tied to a spike. Do not resolve it by guessing.
- One term per concept, from the glossary.
- Keep each doc as short as its content allows. Do not repeat a decision across docs: link the ADR.

## 4. Finish

1. Check that every file exists, that every Mermaid block is valid syntax, and that every ADR is
   linked from the doc that depends on it.
2. Commit in groups (docs, ADRs, milestones). Do not push.
3. Print: the files you created, the milestone table (milestone, number of issue titles, exit
   criteria in one line), and every open question.
