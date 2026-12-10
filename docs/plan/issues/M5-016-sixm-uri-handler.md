# Registered `sixm://` handler and single-instance forwarding

- Milestone: M5 — Launcher v1
- Labels: owner/dev-a, area/sixm-launcher, type/feature, status/provisional, platform/windows
- Size: S
- Depends on: M5-001, M5-006, M5-015
- Budget: none

## Context

A browser link is one of the two entry points into the same connect path
([launcher.md §9.3](../launcher.md#93-direct-connect), work order row 16). The launcher registers
`Software\Classes\sixm` per user in `HKCU` — no admin rights, nothing machine-wide — on first run and
removes it on uninstall. `sixm://<host>:<port>` arrives as an argument, is parsed by the same
`ConnectTarget` parser the address field uses (M5-006) and follows the identical launch-file path, so
there is one code path and not two.

A second instance receives the URL over a named pipe or shows the existing window
([launcher.md §5](../launcher.md#5-installing-the-client-dll)); the single-instance name comes from
M5-015. A malformed address is refused before anything is spawned, with the window kept open.

## Scope

- `crates/adapters/layers/src/platform/windows.rs`: `HKCU\Software\Classes\sixm` registration and
  removal, including the command line that carries the URL, using the launcher's own executable path.
- `apps/launcher/src/main.rs`: URL argument recognition before the window is built, feeding M5-006's
  parser; a malformed address produces the error surface instead of a spawn.
- Strict URI shape (launcher.md §9.3): one `sixm://host[:port]` authority, length-capped, port in
  range; userinfo, query, fragment, percent-escapes in the host, extra arguments and control
  characters are refused. The URI carries no options — nothing in it can reach `--apply-update`,
  a channel switch or a file path.
- Confirmation: a valid URI fills the Connect screen showing host and port (and a known server
  fingerprint) and waits for the user's Connect press. No join ticket is requested and no process
  is spawned on the URI alone; the browser's external-protocol prompt is not this confirmation.
- Single-instance hand-over of the URL to the running launcher (the receiving side of M5-015's held
  name), with the fallback of showing the existing window. The pipe is owner-ACL only and
  length-capped, and the receiving side re-runs the same parser and confirmation — the sending
  process is never trusted to have parsed it.
- Uninstall wiring so the key disappears with the rest of the install (M5-003's uninstall path).
- Unit tests for the argument shapes; the registry write is checked by hand and by reading the key.

## Out of scope

- Mapping the URL onto a server row from the browser (M8).
- The XDG `.desktop` equivalent on Linux ([launcher.md §9.3](../launcher.md#93-direct-connect), M10,
  work order row 23).
- Parsing the address itself (M5-006) and the single-instance name (M5-015).
- Auto-starting the launcher, or a tray icon.

## Acceptance criteria

- `cargo test -p sixm-launcher` includes `args::tests::uri_argument_is_recognised_before_the_window`:
  `sixm://host`, `sixm://host:port` and `sixm://[v6]:port` all produce a connect request, and a
  malformed authority produces the refusal path.
- Manual check, recorded in the M5 exit note: clicking a `sixm://` link in a browser opens the
  launcher, and with a launcher already running the URL reaches the running window instead of a second
  process.
- Manual check: `HKCU\Software\Classes\sixm` exists after first run with the launcher's own path as the
  command, and is gone after uninstall; nothing is written under `HKLM`.
- Manual check: a malformed link (`sixm://`) shows one cause and one next step and starts no process.
- Manual check: a well-formed link opens the Connect screen with the target shown and starts
  nothing until Connect is pressed; a link with a query (`sixm://host?x=1`), userinfo or a
  smuggled `--apply-update` argument is refused before any spawn.
- `cargo test -p sixm-launcher` includes `args::tests::uri_with_query_or_userinfo_is_refused` and
  `args::tests::forwarded_url_is_reparsed_on_receipt`.
- Review check: the registration uses `HKCU` only and needs no elevation.

## Notes / references

- Spikes that can change this issue: M1-011 only if a release refuses to start without its own launcher
  window, which changes what a forwarded URL can do; the registry mechanism itself is unaffected.
- The hand-over transport (named pipe versus a window message) is not named in the plan's module tree:
  `platform/windows.rs` is the only adapter-side home, and the pipe end point is an open question for
  the owner (see report).
- No admin rights, ever: a machine-wide handler would need elevation and would break the per-user
  install folder rule (D2).
- Which browser and shell combinations forward a custom scheme without a prompt is not verified; the
  address field is the fallback and must stay first-class.
