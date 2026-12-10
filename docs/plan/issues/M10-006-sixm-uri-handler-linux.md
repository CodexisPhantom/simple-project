# `sixm://` handler on Linux through an XDG desktop entry

- Milestone: M10 — Platforms
- Labels: owner/dev-a, area/sixm-launcher, area/sixm-layers, type/feature, status/provisional, platform/linux
- Size: S
- Depends on: M5-006, M10-002
- Budget: none

## Context

[launcher.md](../launcher.md) §9.3 makes URI registration per user and names the Linux mechanism in
one line: Windows uses `Software\Classes\sixm` in `HKCU`, and "On Linux M10 uses an XDG `.desktop`
entry with `MimeType=x-scheme-handler/sixm`". This is work order row 23.

The URI is one of two entry points into the same connect path: the URI and the address field both
produce one `ConnectTarget`, which M5-006 turns into the launch file. So this issue adds no parser
and no connect logic — only the desktop-side registration, removal, and the hand-over to a running
launcher. The module tree already reserves the place:
`crates/adapters/layers/src/platform/linux.rs` is described as "prefix path mapping, XDG handler".

## Scope

- `crates/adapters/layers/src/platform/linux.rs`: write and remove the `.desktop` entry under
  `$XDG_DATA_HOME/applications/` with `MimeType=x-scheme-handler/sixm`, and set the default handler
  through `xdg-mime`.
- `apps/launcher/src/main.rs`: the existing `sixm://` argument path, reached through the entry's
  `Exec` line; no new parsing (M5-006's parser is the only one).
- Single-instance hand-over of the URL to a running launcher, reusing the mechanism the Windows
  path uses, so a second link never starts a second launcher.
- Uninstall: remove the entry, unset the association, and report what was left behind in the
  launcher's own uninstall output.
- Registration happens on first run, like the Windows key, not at install time (the plan has no
  install-time step for Linux, and a per-user data file needs no privileges either way).

## Out of scope

- The Windows registry path and its key layout.
- `xdg-desktop-portal` or a D-Bus `OpenURI` handler: the plan names the `.desktop` entry.
- Deeper links (a resource name or a server id in the URI).
- Packaging the launcher so the entry survives a package manager's upgrade (M10-008).
- Browser rows from the master list (M8-007).

## Acceptance criteria

- `xdg-mime query default x-scheme-handler/sixm` prints the SixM entry after the first launcher run,
  and prints nothing after uninstall; both transcripts are in the pull request.
- `xdg-open 'sixm://127.0.0.1:30210'` opens the launcher and reaches the connect path: the launch
  file the launcher writes carries the same target the address field produces for the same input,
  asserted by comparing the two launch files.
- The URI-confirmation rule applies unchanged on Linux (launcher.md §9.3): the link shows the
  target on the Connect screen and nothing spawns or requests a ticket until the user confirms;
  a forwarded URL is re-parsed on receipt, exactly as M5-016 specifies for Windows.
- A malformed URI (`sixm://`, a port that is not a number) starts no layer process, keeps the window
  open and shows the error; the URI parser's unit test from M5-006 covers the same inputs on the
  Linux entry.
- A link arriving while the launcher runs is handed to the running window and no second launcher
  process exists afterwards (counted, transcript).
- Nothing is written outside `$XDG_DATA_HOME` and the launcher's own state root; no `sudo`, no
  system-wide file (checked by listing the paths the test machine gained).
- Removing the launcher's files by hand and re-running reproduces the entry idempotently: running
  the registration twice leaves one entry.

## Notes / references

- Spikes that can change this issue: none of M1-011 or M1-012. The entry is desktop integration; if
  spike 12 changes how the release is started, the start path is M10-002's and this issue calls it.
- Open question: whether the entry should be installed by the package (M10-008) rather than written
  at first run. Both are defensible and the plan does not say; a package-owned entry needs a path
  under the package's data directory that no module tree names.
- Open question: the desktop environment matrix. GNOME, KDE and the two or three common
  `xdg-open` implementations behave differently enough that one manual check on one desktop is
  thin; state which desktops were checked rather than claiming "Linux".
- Related: [launcher.md](../launcher.md) §9.3 and §5 work order row 23; M5-006 for the connect path.
