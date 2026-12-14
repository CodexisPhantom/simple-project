# Governance

## Maintainers

The project has two maintainers, identified in the plan as **dev A** and **dev B**
([risks.md](docs/plan/risks.md)):

- **dev A** owns the game side: host, game adapter, present and input hooks, UI, launcher.
- **dev B** owns the server side: netcode, world, scripting, services, security.

Personal names and handles are not published while the repository is private; they will
be published in this file when the repository goes public.

## How decisions are made

Ordinary changes go by pull request review: a maintainer reviews and merges. Architecture
changes go by ADR: copy [docs/plan/decisions/TEMPLATE.md](docs/plan/decisions/TEMPLATE.md)
to the next free number and get it reviewed like code. No maintainer overrides a locked
decision D1-D18 in [docs/bootstrap/00-context.md](docs/bootstrap/00-context.md) without
recording the conflict as an open question, per the rule at the top of that file.

## Root-key custody

Release signing follows [ADR-0027](docs/plan/decisions/0027-release-signing.md). The two
holders are the two maintainers, each holding the offline root key on a hardware token.
The root key is never on CI. This file contains no key material, token serials, or
recovery secrets.

Succession: a new holder is appointed while both current holders can still act. A
replacement root ceremony needs a launcher update pinning the new root and is planned,
never improvised; the new pinned root ships one cycle ahead of retiring the old root.
Routine release-key rotation needs no launcher release.

Loss: one lost token means revoking and rotating the release key (a root-signed
revocation naming the `key_id`, plus a new 90-day certificate). Both tokens lost means
publishing a new root and forcing the planned launcher update. There is no in-band
recovery.

## Release approval and unreachable maintainer

Release-key use in CI lives in a protected GitHub Actions environment that requires a
maintainer's approval per release job; either maintainer may approve. If one maintainer
is unreachable, the other acts alone for release approval and for urgent release-key
revocation and rotation steps that need only the acting holder. Holder replacement
itself waits until a new holder can be appointed while a current holder still acts, so
root rotation still ships a pinned-root launcher one cycle ahead as ADR-0027 requires.
