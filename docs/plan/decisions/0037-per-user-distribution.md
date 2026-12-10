# ADR-0037: Per-user portable distribution, no machine-wide installer

## Status
Accepted

## Context
The launcher is what a player installs ([ADR-0011](0011-delivery-launcher.md)), and everything it
writes is per user: the mods folder (D2), `%LOCALAPPDATA%\SixM\`, the `sixm://` handler under
HKCU. A machine-wide installer would need elevation, would put an executable in a folder other
users may not write to (breaking self-update, launcher.md §7.4), and would serve several Windows
accounts at once from one binary — none of which the design wants (launcher.md §1, §5).

## Decision
- Windows distribution is a portable per-user executable from the project release page
  (launcher.md §14): Authenticode-signed ([ADR-0036](0036-windows-code-signing.md)), its SHA-256
  printed beside the download, with the page stating plainly that the checksum catches transit
  substitution and the signature carries the publisher identity.
- No machine-wide installer, no elevation prompt, no service, no scheduled task in v1.
  Self-update replaces the executable in place (§7.4); uninstall is a launcher action plus
  documented manual steps for a deleted executable (§14).
- Linux distribution follows the same per-user shape until M10-008 decides the package format
  (tarball/AppImage/`deb`) by amending ADR-0011.

## Consequences
- A user can run the launcher from any per-user folder; a folder the user cannot write to makes
  self-update fail closed and reported, never elevated (§5).
- Multi-account machines treat each account as a separate install, matching D2.

## Alternatives rejected
- MSI/Inno machine-wide installer: elevation, a second update authority competing with the
  signed manifest chain, and Program Files ACLs the launcher never writes to.
- MSIX/Store packaging: see ADR-0036.
