# ADR-0024: Central services logic in `sixm-central`

## Status
Accepted

## Context
`00-context.md` §5.2 lists only the app `sixm-services`; §5.3 rule 6 says apps hold no logic. The
services have four bounded contexts (account, session, license, listing) that need tests
([services.md](../services.md)).

## Decision
Add the core crate `sixm-central` at `crates/core/central/` (M8). It owns the four contexts, the
HTTP router and the database access. `apps/services/` keeps a thin `main.rs`. Token, ticket and
certificate formats stay in `sixm-security`, which the game server also uses.

## Consequences
- The crate map gains one row; the layering check needs no change (the crate lives in `crates/core/`).
- `sixm-central` is game-agnostic and has `#![forbid(unsafe_code)]` like every core crate.

## Alternatives rejected
- Logic in `apps/services` with a `lib.rs`: breaks rule 6, the one exception would invite others.
- One crate per context: four crates for one binary, more surface than the size justifies.
