---
name: Bug report
about: Report something that is not working
title: ""
labels: bug
---

## Context

Which area or crate the bug is in, and what you were doing when it happened.

## What happened

What went wrong, with the exact error, crash, or wrong behaviour.

## What was expected

What should have happened instead.

## How to reproduce

1. Steps, in order, with the server, client, and resource setup.
2. How often it happens: every time, sometimes, once.

## Role and build

- Role (`sixm-telemetry` `Role`): Client, Server, Bot, Launcher, or Services.
- Build: version and commit of the binary or DLL that failed.
- Client only: paste the `dll_version`, `commit`, `game_build`, `phase`, and
  `loader_state` fields from the client status file at
  `%LOCALAPPDATA%\SixM\status\sixm-client.json` (Linux:
  `$XDG_STATE_HOME/sixm/status/sixm-client.json`, fallback
  `~/.local/state/sixm/status/sixm-client.json`), as specified in
  `docs/plan/observability.md` §4.

## Logs

Re-run with `SIXM_LOG=debug` and attach the relevant log lines from
`logs\<role>\` under the SixM state root (`docs/plan/observability.md` §2.3),
plus the crash record if the process died. Remove secrets and tokens first.

## Acceptance criteria

- [ ] The steps above no longer reproduce the bug, proven by a regression
  test, a benchmark, a command, or an in-game check named here.

## Risk and decision refs

Risks `R1-R12` and locked decisions `D1-D18` this touches, from
`docs/bootstrap/00-context.md` (risks are listed in `docs/plan/risks.md`).
Write `none` if it touches neither, and say why.
