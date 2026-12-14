# Security policy

## Reporting a vulnerability privately

Report a suspected vulnerability through GitHub private vulnerability reporting
(security advisories) at
[https://github.com/CodexisPhantom/sixm/security/advisories/new](https://github.com/CodexisPhantom/sixm/security/advisories/new).
Do not open a public issue, pull request, or chat message about a suspected
vulnerability before a fix is available.

No maintainer email address exists yet; GitHub private reporting is the intended channel
once enabled on the public repository. Private vulnerability reporting must be enabled
in the repository settings when the repository becomes public (`Settings > Advanced
Security > Private vulnerability reporting`, or
`PUT repos/<owner>/<repo>/private-vulnerability-reporting`); until then only people
with repository access can report, and a maintainer opens a draft advisory from their
report.

## Coordinated disclosure

Maintainers acknowledge a report within 3 days. The reporter and the maintainers agree
an embargo before details go public; the default is 90 days from the report, shortened
when a fix ships. The reporter is credited unless they ask otherwise.

## CVE assignment

A CVE is assigned through GitHub's CVE Numbering Authority (CNA) role, with the
repository as CNA contact. The advisory is published with the fix, naming the affected
versions.

## Supported versions

The current release on `main` and the `dev` branch head are supported. Older releases
receive a fix only when the same code ships there.

## Safe harbour

Good-faith research against your own server or a local build is welcome; the game
process and other players' machines are not test targets. This matters because a
malicious server can reach a player's machine ([ADR-0007](docs/plan/decisions/0007-security.md),
risk R9 in [risks.md](docs/plan/risks.md)), which is why reports stay private until a
fix ships.
