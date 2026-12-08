# ADR-0001: MVP scope and exit test

## Status
Accepted

## Context
The project needs one testable definition of "the MVP works" before any feature beyond movement
and vehicles is built. Source: `docs/bootstrap/00-context.md` D1.

## Decision
The MVP is: two real players plus bots on one server see each other, walk, sprint and drive
together, enter and leave vehicles as driver and as passenger, and disconnect and rejoin.

Exit test (initial thresholds, tuned in M4): 2 real clients + 6 `sixm-bot`s, a 30-minute session
at 100 ms simulated round-trip time, no crash, remote position error <= 0.5 m on foot and <= 2 m
in a vehicle (owner's log compared with the observer's log), a join or leave visible to others
within 2 s.

## Consequences
- M4 is closed by this test, recorded. Scripting, UI and central services are not on the MVP path.
- The bot and the position log format ([observability.md](../observability.md)) are MVP work.

## Alternatives rejected
- MVP including scripting: delays the first end-to-end proof of the netcode by two milestones.
- MVP with only on-foot sync: vehicles are where ownership hand-over is hardest; leaving them out hides the main risk.
