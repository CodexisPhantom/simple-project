# Security policy

## Reporting a vulnerability

Report a suspected vulnerability through
[GitHub private vulnerability reporting](https://github.com/CodexisPhantom/sixm/security/advisories/new).
Do not open a public issue or pull request, and do not post in a chat, before a fix is available.
A maintainer security address will be listed here as a fallback once one exists.

GitHub private vulnerability reporting works only on a public repository. While this repository is
private, send the report to a maintainer directly. When it goes public, a maintainer enables the
channel under **Settings > Advanced Security > Private vulnerability reporting**.

## Coordinated disclosure

- Maintainers acknowledge a report within 3 days.
- The maintainers and the reporter agree an embargo. The default is 90 days from the report,
  shortened when a fix ships.
- The reporter is credited unless they ask otherwise.

The 3 and 90 day values are initial. A change to them is an edit to this file.

## CVE assignment

The maintainers request a CVE through the GitHub security advisory; GitHub is the CVE Numbering
Authority. The advisory is published with the fix and names the affected versions.

## Supported versions

The current release on `main` and the head of the `dev` branch are supported. An older release
receives a fix only when the same code ships there.

## Safe harbour

Good-faith research against your own server or a local build is welcome. The game process and
other players' machines are not test targets.
