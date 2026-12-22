# Governance

## Maintainers

The project has two maintainers. Their names or handles are published here when the repository
goes public. The split follows [risks.md](docs/plan/risks.md):

| Maintainer | Owns |
|------------|------|
| dev A | Game side: host, game adapter, present and input hooks, UI, launcher |
| dev B | Server side: netcode, world, scripting, services, security |

## Decisions

- An ordinary change is decided by pull request review.
- An architecture change is decided by an ADR: copy
  [the template](docs/plan/decisions/TEMPLATE.md) to the next free number and get it reviewed.
- No maintainer overrides a locked decision (D1-D18 in
  [00-context.md](docs/bootstrap/00-context.md)) on their own. A conflict with a locked decision is
  recorded as an open question.

## Release keys

[ADR-0027](docs/plan/decisions/0027-release-signing.md) defines the keys: an offline root key, and
a release key that the root signs. The launcher pins only the root public key. The root ceremony
and the release pipeline are not built yet; these rules apply once they are. No key material, token
serial, or recovery secret is ever written in this repository.

### Custody and approval

- The two maintainers are the two root-key holders, each with a hardware token. The root key is
  never on CI.
- Either maintainer may approve a release job in the protected GitHub Actions environment.
- Either maintainer may approve a release-key rotation, and signs the new certificate with their
  own token.
- If one maintainer is unreachable, the other acts alone for release approval, rotation, and
  revocation.

### Succession

- A new holder is appointed while both current holders can still act.
- If a holder is lost before that, the remaining holder appoints the replacement while they can
  still act.
- A replacement root needs a launcher update that pins it. It is planned, never improvised.

### Loss

- **One token lost:** revoke and rotate the release key.
- **Both tokens lost:** publish a new root and force the planned launcher update. There is no
  in-band recovery.
- **Root key possibly exposed:** follow "Root compromise or loss" in the
  [ADR-0027 runbook](docs/plan/decisions/0027-release-signing.md#runbook).
