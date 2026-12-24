# Next steps

As of 2026-12-24. [milestones.md](milestones.md) says what each milestone is for; this page says what is left, what can be
tested now, and what several people or agents can do at the same time. Update or delete it when it is no longer true.

## Where it stands

The launcher, the server, scripting and the central services are written, with tests that run on Windows and Linux.
**Nothing has run in the game or been used by hand on a Windows computer yet.** Most open issues wait for exactly that:
their code is merged as "Part of #n", and what is missing is a run by hand.

One server carries **1,024 players** on an Apple M3, measured with bots. The world has room for 2048 entities, players
included.

### What one server carries

Measured on 2026-12-24 with everything in [optimization.md](optimization.md) done: release builds, Apple M3 (8 cores,
16 GB), **server and bots on the same machine**, loopback, scripted movement spread over the map, 12 s per step. Up to 512
players it is one run, from 640 to 1,024 three, above that two.

| Players | Tick p99 (limit 16.6 ms) | Tick mean | Bytes/s per client, mean (limit 20,480 at p99) | Server memory (limit 8 GB) | Server cores |
|---|---|---|---|---|---|
| 128 | 4 ms | 2.3 ms | 8,000 | 40 MiB | 0.3 |
| 256 | 4 ms | 2.2 ms | 6,800 | 64 MiB | 0.3 |
| 512 | 10 ms | 3.2 ms | 6,100 | 114 MiB | 0.5 |
| 640 | 6.4 / 6.0 / 7.1 ms | 4.0 to 4.2 ms | 9,900 | 137 MiB | 0.6 |
| 768 | 5 / 5 / 5 ms | 3.8 to 3.9 ms | 7,300 | 161 MiB | 0.7 |
| 896 | 7.5 / 7.5 / 5 ms | 4.2 ms | 6,900 | 184 MiB | 0.8 |
| 1024 | 7.5 / 7.5 / 7.5 ms | 4.9 to 5.0 ms | 6,900 | 210 MiB | 0.9 |
| 1280 | **25** / 15 ms | 10.3 / 8.7 ms | 9,400 / 9,900 | 280 / 269 MiB | 1.4 |
| 1536 | **25** / **22.8** ms | 10.6 / 13.1 ms | 5,800 / 7,500 | 336 / 344 MiB | 1.8 |
| 1792 | **25** / **25** ms | 17.1 / 16.4 ms | 5,800 / 6,500 | 404 / 398 MiB | 2.0 |

- **The tick time still breaks first**, on the one thread of the simulation. From 1,280 players on the bots take 3 to 4 of
  the 8 cores, so part of that may be the machine. All bots got in and stayed, up to 1,792.
- No tick of the three runs to 1,024 players took more than 9.1 ms, also while 128 joined at once. In the run up to 512
  players a single one took 25 ms.
- With everybody at one spot 1,024 players hold too: p99 10 ms, 11,800 bytes/s, p99 14,000. That is one run.
- At 896 players the snapshots take half of the tick (2.1 ms), interest 1.0 ms, receiving 0.6 ms.
- Not measured: two machines, Linux or Windows, a link with delay or loss, real players, more than a minute.

## 1. What can be tested now

| Test | Needs | Closes, or decides |
|---|---|---|
| Launcher by hand: setup, folder browser, settings, connect, update, `sixm://` link, reports | A Windows computer | #92, #94, #103, #104, #105, #107, #108; the Windows part of #167, #168 |
| Start of the layer and the DLL, then the acceptance run of M2 | Windows, the game, a layer | #106, #109 and the spikes #15, #16, #17, #26; then #29 to #47 one after the other |
| Two players in one world | The run above works | #78 to #83, #88, #89 (D1, the MVP) |
| A server of your own: follow the [guide](../guide/server-owner-guide.md), open UDP and TCP, connect from outside | Any machine with a public address | ADR-0041 in practice |
| Load of one server: `sixm-bot --load-test` | Two machines, so the bots do not take the time of the server. The driver starts the server itself, so it needs a way to load one that runs elsewhere first | #189 |
| Load of the central services for 30 minutes, by hand | PostgreSQL | #192 |
| Restore of a real backup | A deployed instance | #179 |

The first run in the game is worth more than any other item on this page: M2, M4, M7 and a part of M6 stand on it. Do it
before more code is written on top of them.

## 2. What can be implemented now, side by side

None of these needs the game. Each track touches other files than the rest, so each can have its own worktree and person.
Inside a track the order counts.

| Track | Issues, in order | Mostly in | Notes |
|---|---|---|---|
| **A. Load and speed, the rest** | See below | `apps/bot`, `crates/core/sync`, `crates/core/world` | |
| **C. Services package** | #202, then #203 | `ops/`, `docs/` | Needs the decisions on hosting below. The server package of #193 is there. |
| **D. Browser UI outside the game** | #142 install layout and helper, #143 file serving, then #144, #151, #155 (handler) | new `crates/adapters/ui-cef` | #142 and #143 depend on spike #20. Only what does not draw in the game can be finished; a wrong guess there costs rework. |
| **E. UI for scripts** | #150 declarations and generated stubs | `wit/`, `crates/core/scripting/src/generated`, `types/` | Do not run next to other changes of the script API: the generated files conflict. |
| **F. Launcher on Linux** | #194, #198, #200, #201 | `apps/launcher`, `crates/adapters/layers` | Code and tests are possible; that it works needs spike #24. |

D and F are the riskiest without the game.

Done on 2026-12-24: the connection limits as settings (#409), the load driver (#413, #417), more than 430 players in one
server (#416), mimalloc measured and dropped (#419), cheaper snapshots and interest (#420, #421), the Linux package of the
server (#411), and in the launcher deleting the account (#410) and reporting a server (#412).

What is left of track A:

- #183: recorded movement instead of a script; there are no recordings yet.
- #184: the allocation run at 128 bots, the cost of measuring, and a check with `perf` on Linux.
- #188 is not worth it now: the next cost, receiving, takes 0.7 ms of the 16.6 at 1,024 players.
- #189 the curve on two machines, #190 `quinn` or not.
- #430: the release workflow has not run with the new build profile yet.
- [optimization.md](optimization.md) is done. It says what came out, and what is left for a server that has to carry more.

#404, the public server list on GitHub Pages, updated by a GitHub Action every 30 minutes, can start: the repository is
public.

Waiting for something else:

- #145 to #149, #152, #154, #156, #157: the compositor in the game, after spike #20.
- #24, #195 to #197, #199: a Linux computer with the game.
- #48, #49: measurements in the game.
- #181, #182, #191: the code is merged; the numbers come from #189.

## 3. Decisions only the owners can make

The repository is public since 2026-12-24. Still open from before:

- Everybody whose code is in SixM agrees to the [license](decisions/0040-noncommercial-license.md), in writing. A lawyer
  reads it and says what counts as commercial, for example a server that takes donations.
- An agreement for contributors, before code from outside comes in. Without one, the owners may not be able to
  license that code for commercial use.
- The rules of Rockstar and Take-Two on mods and paid servers. Nobody has checked them for this project.
- The texts in `docs/legal/` are drafts. `privacy.md` has no contact address yet, and the launcher tells players who delete
  their account to write to the operators.
- The license texts of the dependencies in every package (#415).

Before a first release:

- The addresses of the services and the updates (`SIXM_SERVICES_URL`, `SIXM_UPDATE_URL`), the hosting, the domain.
  The update server has to answer 404 when there is no `revoked.sig`.
- New keys: the ones in the code are public test keys. The root keys belong on hardware tokens
  ([release-runbook.md](release-runbook.md)).
- The GitHub environment `release` with reviewers and the secret `SIXM_RELEASE_KEY` (#111), and a certificate for Windows
  code signing (#112).
- A mail provider, with SPF and DKIM for the domain (#171).

## 4. Known limits

- `accounts = "optional"` lets a banned player come back as a guest. Bans hold with `required`.
- Players with an account are "player N" in the game: a ticket carries no name.
- The central list does not check that a server is at the address it names, and whoever is taken off it can come back with
  a new key.
- `/info.json` is plain HTTP, so it is shown and never trusted.
- The time limit of a script counts wall-clock time, so a busy machine can stop a script that did little.

## Proposed order

1. The first run in the game, and the launcher by hand on Windows.
2. What the game run finds, then two players in one world (D1).
3. The decisions of section 3, then #404 and a first release.
4. The browser UI in the game (M7), Linux, and the scaling curve.
