# M8 exit test: register, browse, join, revoke

- Milestone: M8 — Central services
- Labels: owner/dev-b, area/services, type/test, status/provisional
- Size: M
- Depends on: M8-007, M8-008, M8-013, M8-014, M8-017
- Budget: none

## Context

This issue carries the M8 exit criterion from [milestones.md §M8](../milestones.md#m8--central-services)
verbatim, as one run: *a player registers, logs in from the launcher, sees a licensed server in the browser
and joins it with a join ticket; an unlicensed server is capped at 8 and absent from the list; a revoked
license delists within one heartbeat interval.*

Every part exists when this issue starts; what does not exist is one recorded run that proves the parts
compose, and the numbers a later reader needs to trust the result. The M4 precedent is the D1 exit test:
one script, one recorded run, numbers in the plan
([milestones.md](../milestones.md#m4--sync-v1--mvp)).

## Scope

- `crates/core/central/tests/exit_run.rs`: the services half, asserted end to end against one local
  instance — register and verify through the fake mailer, log in, browse, mint a ticket, register a
  licensed server, admit the ticket on a stub game server, revoke, observe the delist.
- The launcher half, run by hand in one sitting and recorded: register and log in, open the browser,
  choose the licensed server, join, reach the game.
- One manual stopwatch measurement each of revocation-to-browser-disappearance and
  revocation-to-server-fallback, because the milestone criterion's "within one heartbeat interval"
  conflates two effects (services.md §5): browse visibility ends at once (and ticket minting with
  it), while the server's own delist-and-fallback lands at its next heartbeat (≤ 30 s). Both numbers
  are recorded; milestones.md states the criterion the same way.
- `../services.md` §6: an "M8 exit run" paragraph with the date, the versions, the numbers and the three
  criterion outcomes, so the milestone exit note has a source.

## Out of scope

- Fixing anything the run finds. A failure is a bug issue with a reproduction, not a change made inside
  the exit issue.
- The heartbeat and browse load figures: M8-010.
- A public staging deployment, DNS, ACME certificates and the production database: the run is local, and
  what a production deployment additionally needs is the M10 packaging work plus an operator checklist
  that is not in scope.
- An automated launcher UI test: the launcher half stays manual, as in M5.

## Acceptance criteria

- `cargo test -p sixm-central --test exit_run` passes against a fresh database and a stub game server, and
  its transcript is attached to the pull request. It asserts, in order: account registered and verified,
  session obtained, one licensed server visible in `GET /v1/servers`, a 163-byte ticket minted for that
  server's key, the ticket accepted by the stub server's admission, then revocation → the heartbeat ack
  carries `LicenseState::Revoked`, the server delists itself, and the listing disappears from the next
  browse page.
- The unlicensed half of the criterion is asserted twice: a developer-mode server never appears in
  `GET /v1/servers` (`browser::tests::unlicensed_absent`, M8-013) and refuses a ninth player
  (`cargo test -p sixm-security` admission test from M3-005, re-run here by name in the transcript).
- The manual run is recorded with: the launcher log excerpt showing the phases, the services log excerpt
  showing six requests, stopwatch times from revoke to browser-disappearance (immediate; ≤ 30 s
  asserted) and to server-side developer-mode fallback (≤ one heartbeat interval after a successful
  heartbeat), and the
  in-game screenshot of the joined session with the ticket's account id. All four attached to the pull
  request, and the numbers copied into [services.md §6](../services.md#6-tests).
- The run leaves no credential behind: `grep` for the password, the access token and the refresh token over
  the launcher log, the services log, the diagnostics zip and the launch payload finds nothing, with the
  transcript attached.
- Every criterion above maps to one line in [milestones.md §M8](../milestones.md#m8--central-services); the
  paragraph written into [services.md §6](../services.md#6-tests) lists them one for one, so a reader can
  check the exit claim without this issue.
- `cargo clippy --workspace --all-targets -- -D warnings` green.

## Notes / references

- Spikes that can change this issue: **M1-006** for the game connection inside the manual run (if the DLL
  needs a launcher relay, the manual half is recorded through the relay and the criterion is unchanged); it
  does not change the services half. Nothing else: the services run on a machine with no game
  ([services.md §7](../services.md#7-spike-dependencies)).
- The owner label is dev-b because the automatable half and the failure analysis are services work; the
  launcher half is performed by dev-a in the same sitting, and [milestones.md](../milestones.md) already
  writes two-owner exit issues for M4 as "dev-a + dev-b". If the tracker wants both labels on one issue,
  this is the one.
- Open question, one line to add to the tree: `crates/core/central/tests/exit_run.rs` is not one of the
  seven test files in [services.md §1](../services.md#1-crates-and-modules). The alternative is a run that
  invokes the four existing flow tests in sequence, which is what this issue composes anyway; a named file
  makes the order visible.
- Open question: the local run needs a certificate the launcher trusts. No document decides how the
  launcher trusts the services' TLS endpoint (see M8-007's open question); until it is answered the run
  uses a locally trusted test certificate, and the choice is recorded in the paragraph.
- The run is deliberately small — one account, one server, one player. It proves composition, not
  capacity; M8-010 owns capacity and M9 owns scale.
- Related: [milestones.md §M8](../milestones.md#m8--central-services),
  [services.md §4](../services.md#4-how-a-game-server-validates-a-player) (the flow being proven),
  [services.md §6](../services.md#6-tests) (where the numbers land).
