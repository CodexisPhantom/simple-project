# Governance, contributing conduct, and security disclosure policy

- Milestone: M0 — Foundation
- Labels: owner/dev-a, owner/dev-b, area/docs, type/docs, type/security
- Size: M
- Depends on: M0-005
- Budget: none

## Context

Two maintainers hold the offline root signing key ([ADR-0027](../decisions/0027-release-signing.md)),
and the launcher pins their public key in every player's install: losing a holder, disagreeing, or
being unreachable is a project outage, not a private inconvenience. The repository has
`CONTRIBUTING.md` (branches, commits, local CI) and `LICENSE`, but no code of conduct, no
`SECURITY.md`, and no governance text: nobody outside the two authors knows who decides, who holds
the root key, or how to report a vulnerability without opening a public issue. A SixM vulnerability
is unusually sensitive because a malicious server already reaches players' machines through the
client sandbox boundary ([ADR-0007](../decisions/0007-security.md), risk R9).

## Scope

- `CODE_OF_CONDUCT.md`: a short code of conduct (Contributor Covenant text, adapted with a named
  reporting contact) linked from `CONTRIBUTING.md`. Enforcement contact is a maintainer address,
  never a public issue.
- `SECURITY.md`: the disclosure policy.
  - Report privately: GitHub private vulnerability reporting (security advisories) on the
    repository, with the maintainer security address as fallback once one exists.
  - No public issue, pull request, or chat message for a suspected vulnerability before a fix.
  - Coordinated disclosure: maintainers acknowledge within 3 days (initial, tune when a second
    maintainer routine exists), agree an embargo with the reporter (default 90 days from the
    report, shortened when a fix ships), and credit the reporter unless they ask otherwise.
  - CVE assignment through GitHub's CVE Numbering Authority role as the repository's CNA contact;
    the advisory is published with the fix, naming affected versions.
  - Supported versions: the current release on `main` and the `dev` branch head; older releases
    receive a fix only when the same code ships there.
  - Safe harbour: good-faith research against your own server or a local build is welcome; the
    game process and other players' machines are not test targets.
- `GOVERNANCE.md`: who the maintainers are (the two developers, by name or handle once public),
    what each owns ([risks.md](../risks.md) already splits game side and server side), and how a
  decision is made: ordinary changes by pull request review, architecture changes by ADR
  ([M0-005](M0-005-issue-and-adr-templates.md)), and no maintainer override of a locked decision
  ([00-context.md](../../bootstrap/00-context.md) D1–D18) without recording the conflict.
- Root-key custody in `GOVERNANCE.md`, linking [ADR-0027](../decisions/0027-release-signing.md)
  without printing key material or token serials: the two holders, the succession rule (a new
  holder is appointed while both current holders can still act; a replacement root ceremony needs
  a launcher update and is planned, never improvised), and the loss rule (one lost token: revoke
  and rotate the release key; both lost: publish a new root and force the planned launcher
  update). The release-key approval step in CI is named the same way.
- `CONTRIBUTING.md`: link the three new files in an opening section, add the dependency review
  rule from [M0-011](M0-011-supply-chain-cargo-deny-and-cargo-audit.md), and replace the "(to be
  added)" issue-template note per M0-005 if that has not landed yet.

## Out of scope

- Foundation, fiscal, or trademark arrangements.
- A public security contact address on a domain the project does not own yet; GitHub private
  reporting is the channel until then.
- Key generation or the root ceremony itself: [ADR-0027](../decisions/0027-release-signing.md)
  and M8 own the mechanics; this issue writes who holds what and what happens on loss.

## Acceptance criteria

- `CODE_OF_CONDUCT.md`, `SECURITY.md` and `GOVERNANCE.md` exist at the repository root;
  `CONTRIBUTING.md` links all three and the dependency review rule.
- `SECURITY.md` names a working private channel (GitHub private vulnerability reporting enabled on
  the repository, shown in a screenshot or settings quote in the pull request), the embargo
  default, and the CVE path, in that order.
- `GOVERNANCE.md` names both root-key holders (or states where the names will be published when
  the repository goes public), the succession and loss rules, and contains no key material, token
  serials, or recovery secrets.
- The maintainer list, the owner split, and the decision process in `GOVERNANCE.md` do not
  contradict [risks.md](../risks.md) or [ADR-0027](../decisions/0027-release-signing.md); a reader
  can tell who approves a release-key rotation and who acts if one maintainer is unreachable.
- Risk R13 in [risks.md](../risks.md) (maintainer bus factor / key loss) cites this issue as its
  mitigation once the files land.

## Notes / references

- Trust boundary: the root key signs what the launcher installs into every player's game process
  ([ADR-0027](../decisions/0027-release-signing.md)). Governance text is a security control here,
  not ceremony: it decides in advance who may rotate that key and who acts when a holder is lost.
- Embargo and CVE wording follows GitHub's security advisory model; adjust the numbers when the
  two-maintainer routine exists, and record the change as an edit to `SECURITY.md`.
- Decision refs: [ADR-0027](../decisions/0027-release-signing.md),
  [ADR-0007](../decisions/0007-security.md), risk R13.
