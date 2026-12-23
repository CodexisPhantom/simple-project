# Next steps

As of 2026-12-23. [milestones.md](milestones.md) says what each milestone is for; this page says what is left, what can be
tested now, and what several people or agents can do at the same time. Update or delete it when it is no longer true.

## Where it stands

The launcher, the server, scripting and the central services are written, with tests that run on Windows and Linux.
**Nothing has run in the game or been used by hand on a Windows computer yet.** Most open issues wait for exactly that:
their code is merged as "Part of #n", and what is missing is a run by hand.

There was no load test of a game server with many clients. The largest run had 8 bots over a slow link. The world has
room for 2048 entities, players included; how many players a machine carries is not known.

## 1. What can be tested now

| Test | Needs | Closes, or decides |
|---|---|---|
| Launcher by hand: setup, folder browser, settings, connect, update, `sixm://` link, reports | A Windows computer | #92, #94, #103, #104, #105, #107, #108; the Windows part of #167, #168 |
| Start of the layer and the DLL, then the acceptance run of M2 | Windows, the game, a layer | #106, #109 and the spikes #15, #16, #17, #26; then #29 to #47 one after the other |
| Two players in one world | The run above works | #78 to #83, #88, #89 (D1, the MVP) |
| A server of your own: follow the [guide](../guide/server-owner-guide.md), open UDP and TCP, connect from outside | Any machine with a public address | ADR-0041 in practice |
| Load of one server (section 2, track A first) | Two machines, so the bots do not take the time of the server | #183, #189 |
| Load of the central services for 30 minutes, by hand | PostgreSQL | #192 |
| Restore of a real backup | A deployed instance | #179 |

The first run in the game is worth more than any other item on this page: M2, M4, M7 and a part of M6 stand on it. Do it
before more code is written on top of them.

## 2. What can be implemented now, side by side

None of these needs the game. Each track touches other files than the rest, so each can have its own worktree and person.
Inside a track the order counts.

| Track | Issues, in order | Mostly in | Notes |
|---|---|---|---|
| **A. Load and speed** | #183 load driver, then #184 report, #185 mimalloc, #186 to #188 top costs, #189 curve, #190 `quinn` or not | `apps/bot`, `crates/core/telemetry`, later what the profile points to | A server takes 10 connections a minute from one address (`CONNECTIONS_PER_MINUTE_PER_IP`), so bots on one machine cannot fill it. Make that a server setting first; players behind one router need it too. |
| **B. Linux server** | #193 | `ops/`, release workflow | The first thing server owners will ask for. |
| **C. Services package** | #202, then #203 with B | `ops/`, `docs/` | Needs the decisions on hosting below. |
| **D. Browser UI outside the game** | #142 install layout and helper, #143 file serving, then #144, #151, #155 (handler) | new `crates/adapters/ui-cef` | #142 and #143 depend on spike #20. Only what does not draw in the game can be finished; a wrong guess there costs rework. |
| **E. UI for scripts** | #150 declarations and generated stubs | `wit/`, `crates/core/scripting/src/generated`, `types/` | Do not run next to other changes of the script API: the generated files conflict. |
| **F. Launcher on Linux** | #194, #198, #200, #201 | `apps/launcher`, `crates/adapters/layers` | Code and tests are possible; that it works needs spike #24. |
| **G. Gaps in the launcher** | No issues yet: delete an account, report a server | `apps/launcher` | The services have both. Do not run next to F. |

Good first set of three: **A, B and G**. D and F are the riskiest without the game.

Waiting for something else:

- #404, the public server list on GitHub Pages, updated by a GitHub Action every 30 minutes: when the repository is public.
- #145 to #149, #152, #154, #156, #157: the compositor in the game, after spike #20.
- #24, #195 to #197, #199: a Linux computer with the game.
- #48, #49: measurements in the game.
- #181, #182, #191: the code is merged; the numbers come from track A.

## 3. Decisions only the owners can make

Before the repository is public:

- Everybody whose code is in SixM agrees to the [license](decisions/0040-noncommercial-license.md), in writing. A lawyer
  reads it and says what counts as commercial, for example a server that takes donations.
- An agreement for contributors, before code from outside comes in. Without one, the owners may not be able to
  license that code for commercial use.
- The rules of Rockstar and Take-Two on mods and paid servers. Nobody has checked them for this project.
- The texts in `docs/legal/` are drafts.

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

1. The first run in the game, and the launcher by hand on Windows. At the same time tracks A, B and G.
2. What the game run finds, then two players in one world (D1).
3. The decisions of section 3, then the repository public, #404 and a first release.
4. The browser UI in the game (M7), Linux, and the scaling curve.
