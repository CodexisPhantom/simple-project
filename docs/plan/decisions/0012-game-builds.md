# ADR-0012: Per-build data files

## Status
Accepted

## Context
A new game build moves offsets and signatures (R8). The current build is Xbox 1.0.2.1
(`game_scarlett_master.exe`, PE timestamp `1794606036`). Source: `docs/bootstrap/00-context.md` D12.

## Decision
Every native id, hash, offset, signature and task token lives in `data/builds/<build-id>.toml`,
selected at runtime. The build is identified by PE timestamp plus a hash of the image. Only
1.0.2.1 is filled in. On an unknown build the client refuses to start and logs why.

## Consequences
- Format in [game-adapter.md](../game-adapter.md). Only `sixm-gta6` reads build data (layering rule 2).

## Alternatives rejected
- Constants in code: every build needs a release and a code change.
- Best-effort guessing on unknown builds: silent memory corruption.
