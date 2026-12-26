# Logs and performance

## Logs

The server prints its lines and also writes them to files: `logs/server/` in its data folder
(`/var/lib/sixm/logs/server/` on the Linux package). Files are kept for 7 days and up to 200 MB. Change this in
[`[log]`](settings.md#log).

To find a problem, set `SIXM_LOG=debug` or `[log] filter = "debug"`, and restart.

A crash leaves a record in `dumps/` in the data folder. Attach it, with the log, when you report a bug.

## Numbers

In the [console](admin.md#console-commands):

- `metrics` shows what the server measures, such as the players and the time of a tick.
- `perf` shows what each part of a tick cost since the last look.
- `resmon` shows what each resource costs.

The log has only what matters: who joins and leaves, warnings and errors. To have the numbers in it too, every
5 seconds in a long line with `event="metrics"`, set `SIXM_LOG=info,sixm_server::listen=debug`.

There is no web page or network port for these numbers on a game server.

## How many players fit

The server has 16.6 ms for each tick. These numbers come from one test with bots on 2026-12-24, on an Apple M3 (8
cores, 16 GB, macOS), with the bots on the same computer:

| Players | Tick time, 99 of 100 | Data per player and second | Memory | Cores used |
|---|---|---|---|---|
| 128 | 4 ms | 8,000 bytes | 40 MiB | 0.3 |
| 512 | 10 ms | 6,100 bytes | 114 MiB | 0.5 |
| 1,024 | 7.5 to 10 ms | 6,900 to 7,800 bytes | 210 MiB | 0.9 |
| 1,280 | 15 to 25 ms | 6,900 to 9,900 bytes | 270 to 280 MiB | 1.4 |

Up to 1,024 players the server kept its times. At 1,280 ticks came too late in two of three runs.

What this does not tell you:

- Linux and Windows servers were not measured, and no real network.
- Bots are not players with a game. Your resources also cost time.
- The game runs on one thread. A faster core helps more than more cores.

Start with a small `max_players`, watch `perf` and raise it step by step. The
[whole report](../../plan/scaling.md) has every run.

## Next

- [Problems and solutions](problems.md)
- [Updates and backups](updates-backups.md)
