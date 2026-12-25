# Spike 12 extension: CEF under larp Proton

- Milestone: M10 — Platforms
- Labels: owner/dev-a, area/sixm-ui-cef, type/spike, status/provisional, platform/linux
- Size: M
- Depends on: M1-012, M7-002, M7-003, M7-005
- Budget: B2 (<= 0.05 ms per present), B4 (<= 250 MB CEF processes)

## Context

[ui.md](../ui.md) §5 work order row 19 is tagged "M1 spike 12 / M10". Spike 12 as written in
[milestones.md](../milestones.md) M1 repeats spikes 1, 4, 6 and 7 under larp's Proton release, and
the CEF check of spike 8 is not one of them, so it has no home until this issue.

ui.md §9 states what is at stake: "the loader, quinn and the present hook are expected to work;
whether CEF's shared textures can be opened on vkd3d-proton's device is not known". Two of that
document's open questions are also unowned: whether `CefInitialize` with
`multi_threaded_message_loop = 1` works under Wine, and whether Chromium's sandbox starts there.
[launcher.md](../launcher.md) §8's last bullet agrees: "Under Proton the paths differ and are
unverified (R7, spike 12) — M10".

R6 is the risk, and [answers-A](../../bootstrap/answers-A.md) Q6 fixes the fallback in advance: if
shared textures do not work under Proton, the Linux client ships without in-game UI and no CPU-copy
path is added (D10). So this spike has a defined answer for one of its two outcomes.

## Result so far

The sandbox question is answered for Wine 9.0 (#476, x86-64 Linux): Chromium's sandbox starts and
restricts nothing, and GE-Proton11-19 logs `TokenRestrictedSids` as unhandled
([ui.md](../ui.md) §9 has the facts). So there are no pages under Proton in v1: the helper tries a
restricted token at start, refuses, and waits for the client to end it. No other process of CEF
starts, and no setting changes that. What is left of this spike: the same under the larp Proton
release, and, only if its Wine enforces the restriction, the textures and the numbers below.

## Scope

- Run spike 8's checks under the larp Proton release: the CEF bundle outside the mods folder,
  `libcef.dll` loaded by full path, `sixm-ui-helper` started with its sandbox on, one test page
  through `OnAcceleratedPaint`, `OpenSharedHandle` on the device vkd3d-proton hands us, and the
  composite inside the present hook.
- Measure, with spike 8's method so the numbers are comparable: composite cost per present, the sum
  of CEF process working sets, the paint rate against the configured frame cap, and behaviour on
  `ResizeBuffers` and alt-tab with a page visible.
- Confirm the install layout and version check on Linux: where the bundle lives inside the prefix,
  whether `version.txt` is readable by the Windows process there, and whether the launcher's repair
  action reaches it.
- Write the result into [ui.md](../ui.md) §9 (rewrite the Proton paragraph) and
  [launcher.md](../launcher.md) §8 (the bundle under Proton). Amend
  [ADR-0010](../decisions/0010-in-game-ui.md) if the Linux answer changes what "in-game UI" means
  for v1.

## Out of scope

- Fixing whatever breaks. If the answer is "works with change X", X is filed as a new M10 issue and
  listed in the report; it is not silently absorbed here.
- Building CEF for Linux, a Wine-native CEF, or a CPU-copy paint path (D10 rejects the last one).
- Proton version pinning, Steam Deck, and the Windows measurements (spike 8's).
- The rest of spike 12, which is M1-012 and M10-003.

## Acceptance criteria

- `docs/plan/ui.md` §9 carries a result paragraph that answers open questions 7 and 8 of that
  document and states in one line whether in-game UI ships on Linux in v1.
- `docs/plan/launcher.md` §8's "under Proton the paths differ and are unverified (R7, spike 12) —
  M10, open question" is replaced by resolved statements: the bundle's location inside the prefix,
  whether `version.txt` works there, and whether the repair action does.
- Measured numbers are in the result, not just a verdict: composite cost per present against B2,
  total CEF working set against B4, paint rate against the configured cap, and the `ResizeBuffers`
  and alt-tab behaviour, each with the method that produced it.
- One of two outcomes is recorded with evidence:
  - shared textures open and a page composites in the present hook — screenshot plus the numbers; or
  - they do not, and the documented fallback is asserted on Linux: `ui.available = false`, no page
    materialised, `SendNUIMessage` a logged no-op, no CEF process started, and a RAM delta near zero
    against the no-UI client (ui.md §9, D10).
- The pull request states whether the harness was throwaway or M7's own code, and the merged diff
  contains no production code that the result did not justify.
- If a decision changed, the ADR is amended in the same pull request; if none did, the result says
  so in one sentence.

## Notes / references

- Spikes that can change this issue: M1-012 (which is why it exists), M1-008 (the Windows spike this
  repeats), M1-007 (the present hook the composite runs in).
- Open question: harness or M7 code. The dependency list assumes M7 exists, so the answer is about
  our real path. A throwaway harness built on spike 8's code would answer earlier but would answer
  for code we then discard. Recommended: wait for M7-003 and M7-005, which makes this issue the last
  one M10 can close.
- Open question: whether the helper process is startable at all under the release's wrapper. If it is
  not, the Linux answer is "no UI" for a reason unrelated to textures, and that distinction belongs
  in ui.md §9 rather than in a bug report.
- If the answer is "no UI on Linux", M10-005 records the no-UI configuration and the M10 exit note
  says so; the client otherwise behaves identically (answers-A Q6).
- Related: R6, R7 in [risks.md](../risks.md); ui.md §8 for the install layout and process model.
