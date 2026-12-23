# ADR-0004: GPL-3.0-or-later

## Status
Replaced by [ADR-0040](0040-noncommercial-license.md).

## Context
larp and its forks are GPL-3.0; ViceHook and Kerosene are MIT
(`third_party/larp/Cargo.toml`; `third_party/vicehook/LICENSE`). Source: `docs/bootstrap/00-context.md` D4.

## Decision
SixM is GPL-3.0-or-later. Code may be reused from every `third_party` project. Each reused piece
gets a row in `THIRD_PARTY_NOTICES.md` (source, path, license, commit).

## Consequences
- Proprietary libraries that conflict with the GPL are excluded (for example Ultralight, [ADR-0010](0010-in-game-ui.md)).
- A fork can remove the developer-mode cap; enforcement lived in the services ([ADR-0009](0009-server-licensing.md), since replaced).

## Alternatives rejected
- MIT/Apache: would forbid copying GPL code from larp and its forks.
