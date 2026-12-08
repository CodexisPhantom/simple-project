# FiveM baseline

What FiveM does on GTA V for the metrics SixM compares, with a source for every figure. M9
publishes the SixM curve next to this file ([performance.md](performance.md#m9-method-max-players-per-process)),
so this is the "before" column of that comparison.

Two rules hold throughout. A figure is cited with its URL and its date (accessed or published); a
metric that has no published figure says **to measure** and names the FiveM instrument M9 would use.
No number here is estimated or derived.

Finding that shapes the table: Cfx.re publishes limits, tick settings and measurement *tooling*, but
no per-player CPU, bandwidth, frame-cost or RAM figures. Every performance number FiveM-side is
therefore "to measure" today, and M9 has to produce it on a FiveM server or leave the row open.

Sources accessed 2026-12-08. FiveM for GTAV Legacy and FiveM for GTAV Enhanced (`legacy-vs-enhanced`)
differ in networking; a figure marked "legacy" is not valid for Enhanced and the reverse.

## Metrics

| Metric | FiveM figure | Conditions | Source | SixM budget (D15, via [performance.md](performance.md#budgets)) |
|---|---|---|---|---|
| Max players per server process | 2048 ceiling | `sv_maxClients` is an integer 1–2048 | [docs: server-commands](https://docs.fivem.net/docs/server-manual/server-commands/) (accessed 2026-12-08) | none yet: D6 sets no fixed number, M9 publishes the measured max |
| Slots out of the box | 48 | OneSync free up to 48 slots; higher tiers are paid; the official vanilla `server.cfg` template ships `set onesync on` + `sv_maxclients 48` | [docs: OneSync](https://docs.fivem.net/docs/scripting-reference/onesync/), [docs: vanilla server setup](https://docs.fivem.net/docs/server-manual/setting-up-a-server-vanilla/) (accessed 2026-12-08) | not applicable (D9: 8 players without a license key) |
| Largest load test Cfx.re reported | ~600 players | OneSync Infinity, 2020, "on a server with minimal resources"; Infinity was capped at 1024 then | [forum: OneSync 'Infinity': how to use it](https://forum.cfx.re/t/onesync-infinity-how-to-use-it/996612) (published 2020-01-30) | M9 step-up test ([performance.md](performance.md#m9-method-max-players-per-process)) |
| Servers in production above 1000 | "servers handling 1000+ concurrent players" | stated, no figures, no hardware | [docs: OneSync](https://docs.fivem.net/docs/scripting-reference/onesync/) (accessed 2026-12-08) | none yet |
| Server sync tick rate | 60 Hz default, range 1–120 | `sv_syncTickRate` (replaces `sv_useAccurateSends`); higher = lower latency, more CPU | [docs: server-commands](https://docs.fivem.net/docs/server-manual/server-commands/) (accessed 2026-12-08) | B5: 30 Hz fixed simulation tick, ≤ 16.6 ms CPU per tick |
| Sync tick rate used for Cfx.re's own benchmarks | 120 ticks/s | GTAV Enhanced; "the performance comparison graphs from our first development update were already captured with OneSync running at 120 ticks per second" | [forum: Development Update #3](https://forum.cfx.re/t/development-update-3-fivem-for-gtav-enhanced/5415045) (published 2026-07-15) | B5 as above |
| Server CPU per player per tick | to measure | Cfx.re exposes tick-time histograms for the main, network and sync threads on `/perf` (three metrics on Legacy, 80+ on Enhanced); no published value | instrument: [forum: Development Update #3](https://forum.cfx.re/t/development-update-3-fivem-for-gtav-enhanced/5415045) (2026-07-15) | B5 |
| Server CPU at equal player count, Enhanced vs Legacy | qualitative only: "reduced bandwidth, CPU, and memory consumption at equivalent player counts" | no figures; the post's charts are images | [forum: Development Update](https://forum.cfx.re/t/development-update-fivem-for-gtav-enhanced/5391635) (published 2026-03-18) | B5, B6 |
| Server RAM per player / per entity | "reducing RAM usage by up to 50%" (Enhanced vs Legacy) | no absolute figure | [forum: Development Update #3](https://forum.cfx.re/t/development-update-3-fivem-for-gtav-enhanced/5415045) (2026-07-15) | server RAM ceiling 8 GB (initial, [performance.md](performance.md#m9-method-max-players-per-process)) |
| Bandwidth per player | to measure | The only official bandwidth claims are qualitative; instrument is `netgraph` (client, "packets and bytes received/sent per second") | instrument: [docs: client console commands](https://docs.fivem.net/docs/client-manual/console-commands/) (accessed 2026-12-08) | B6: per [networking.md](networking.md), with the arithmetic shown there |
| Entity culling throughput | ~16 players per tick before Enhanced; culling now runs across multiple cores in the sync pipeline | Legacy culling ran single-threaded on the sync thread; the post describes "thousands of players at 30 Hz" as the failing case | [forum: Development Update #3](https://forum.cfx.re/t/development-update-3-fivem-for-gtav-enhanced/5415045) (2026-07-15) | interest management in [networking.md](networking.md) |
| Interest-management radius | focus zone hardcoded to 424 units around a player | OneSync Infinity; outside it no player or ped/vehicle entities are created client-side | [docs: OneSync](https://docs.fivem.net/docs/scripting-reference/onesync/) (accessed 2026-12-08) | R4: nearest N entities, N per build |
| Client CPU added per frame | to measure | instrument: `profiler record <frames>` captures per-frame and per-script-thread ms; resmon shows per-resource ms | instruments: [docs: profiler](https://docs.fivem.net/docs/scripting-manual/debugging/using-profiler/), [docs: client console commands](https://docs.fivem.net/docs/client-manual/console-commands/) (accessed 2026-12-08) | B1: ≤ 1 ms per frame |
| Client RAM added | to measure | instrument: `strmem` for streaming memory, private-bytes delta of the client process tree | instrument: [docs: client console commands](https://docs.fivem.net/docs/client-manual/console-commands/) (accessed 2026-12-08) | B3: ≤ 150 MB without UI |
| NUI (CEF) RAM | to measure | CEF renders off-screen into a texture; memory scales with the pages a server loads, so there is no meaningful single number | [docs: NUI](https://docs.fivem.net/docs/scripting-manual/nui-development/), [NUIInitialize.cpp:1562](https://github.com/citizenfx/fivem/blob/master/code/components/nui-core/src/NUIInitialize.cpp) (accessed 2026-12-08) | B4: ≤ 250 MB, processes counted (initial, M1 spike 8) |
| NUI (CEF) process count and shape | structure sourced, count to measure | `CefSettings.windowless_rendering_enabled = true`, `multi_threaded_message_loop = true`, and helper processes launched from a separate `ChromeBrowser` subprocess binary: CEF's own browser/renderer/GPU processes plus one browser per NUI window, on top of a single root NUI browser | [NUIInitialize.cpp:1562-1600](https://github.com/citizenfx/fivem/blob/master/code/components/nui-core/src/NUIInitialize.cpp), [NUIWindow.cpp:225](https://github.com/citizenfx/fivem/blob/master/code/components/nui-core/src/NUIWindow.cpp), [CefOverlay.cpp:177](https://github.com/citizenfx/fivem/blob/master/code/components/nui-core/src/CefOverlay.cpp) (accessed 2026-12-08) | B4 counts CEF processes explicitly |
| NUI frame cost in the game's present path | to measure | the game-side blit is a device-context `CopyResource` on the D3D11 path, not a CPU copy | [GtaNui.cpp:103-106](https://github.com/citizenfx/fivem/blob/master/code/components/glue/src/GtaNui.cpp) (accessed 2026-12-08) | B2: ≤ 0.05 ms per present |
| Lua call overhead (native call, event dispatch) | to measure | runtime is "a modified version of Lua 5.4 ... called CfxLua"; Lua 5.3 compatibility removed October 2026; no published per-call cost | [docs: Scripting in Lua](https://docs.fivem.net/docs/scripting-manual/runtimes/lua/) (accessed 2026-12-08) | none yet; D5's per-resource CPU budget and M1 spike 10 set it |
| resmon numbers | to measure | `resmon true` opens the client resource monitor: "CPU usage and memory usage for each resource"; requires client developer mode (`sv_devMode true` on Enhanced); no published baseline | [docs: client console commands](https://docs.fivem.net/docs/client-manual/console-commands/) (accessed 2026-12-08) | D18 item 5 (per-resource profiler, server and client) |

## How M9 measures the same metric on SixM and, where possible, on FiveM

The SixM side is already defined; do not restate it. Use
[performance.md § M9 method](performance.md#m9-method-max-players-per-process): one documented
hardware profile, `sixm-bot` replaying M4 movement recordings, step-up by 8 players every 2 minutes
until B5, B6 or server RAM breaks, recording players / tick p50-p99-max / CPU per player per tick /
bandwidth per client / RSS per step.

FiveM side, only for the rows that say "to measure", and only under the same hardware profile and
the same scenario shape (players spread over the map, on foot and in vehicles, one routing bucket):

1. Fix the artefact and mode before measuring: one FXServer artifact version, OneSync on,
   `sv_syncTickRate` at its default 60 first and then 120, and record whether the client build is
   Legacy or Enhanced. A row measured on Legacy is not a baseline for Enhanced.
2. Server tick time and CPU per player per tick: scrape `/perf` (Prometheus histograms for the
   main, network and sync threads) while stepping the player count the way M9 does. On Legacy the
   endpoint exposes three histograms only, which is a limit of the baseline, not of the method.
3. Bandwidth per player: on the client, `netgraph true` and read bytes received/sent per second;
   on the server, the same figure from the `/perf` UDP counters. Report the mean and p99 per
   player, as B6 does.
4. Client frame cost: PresentMon frame-time p50/p99 with and without FiveM connected on the same
   machine and the same in-game scene, then `profiler record 500` for the per-script-thread split.
   The delta is what the row asks for; the absolute frame time is GTA V's.
5. Client RAM: private bytes of the whole FiveM client process tree, sampled at the main menu after
   connect and after 30 minutes, minus the same measurement without FiveM loaded.
6. NUI RAM and process count: count the process tree (the client, CEF's helper processes, one per
   NUI window), sum private bytes, first with no UI resource and then with 5 UI pages; that second
   configuration is the one B4 compares against.
7. Lua call overhead: a throwaway resource that times N native calls and N event round trips with
   the profiler and with `os.clock` inside the runtime, published as µs per call. Not comparable
   across languages, only across runtimes of the same call.
8. resmon numbers: with `sv_devMode true`, read resmon per resource for the same 5-resource set M9
   uses for SixM, so the two profilers are compared on equal work.

If a FiveM server cannot be run on the M9 hardware (no licence tier for the slot count, no bot
clients, no controlled scene), the row stays "to measure" and the file keeps saying so. Do not
substitute a number from a forum post.

## Open questions

- Does M9 measure FiveM directly at all, or only cite this file? [performance.md](performance.md)
  carries the same question; it decides whether any "to measure" row ever gets a value.
- Slot ceiling versus tier: 2048 is the software ceiling, but slots above 48 need a paid Element
  Club tier, so a like-for-like max-players comparison against SixM may need a licence the project
  does not have. Resolve before the first M9 publication.
- Legacy or Enhanced as the baseline: Enhanced's sync tick, culling and RAM figures differ from
  Legacy's by Cfx.re's own account, and part of the community still runs Legacy. Pick one and date it.
- FiveM has no bot client: the step-up scenario depends on real players or on driving the game
  client artificially. If neither is available, the server-side rows can still be measured with
  connected-but-idle clients, which weakens the comparison and must be stated in the publication.
- Cfx.re's numbers for bandwidth and CPU are charts in announcement posts, not data. If M9 wants a
  published comparison rather than a measured one, someone has to read values off images, which
  this file will not do.
