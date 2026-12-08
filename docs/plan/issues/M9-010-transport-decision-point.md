# Transport decision point: keep `quinn` or replace it

- Milestone: M9 — Scale
- Labels: owner/dev-b, area/net, area/performance, type/spike, status/provisional
- Size: S
- Depends on: M9-006, M9-003, M1-006
- Budget: B5 (<= 16.6 ms CPU per tick), B6 (bandwidth per client)

## Context

D16 chose QUIC through `quinn` "behind a `sixm-net` interface so it can be replaced if M9 measurements say
so" (ADR-0016), and [../networking.md#2-transport](../networking.md#2-transport) repeats the promise: "a
different transport can replace it if the M9 measurement says so". Work-order row 25 of
[../networking.md#5-work-order](../networking.md#5-work-order) is the decision point, and the spike table
row "M9, transport measurement" is the trigger: if `quinn`'s overhead dominates a budget, the transport is
replaced behind the seam and the wire format, being transport-independent, stays.

The seam is `crates/core/net/src/transport.rs` (`Transport`, `ConnectionLike`, `Listener`) with
`quic.rs` the only module that names quinn types. That is the entire surface a replacement has to satisfy,
which is what makes this a one-day decision rather than a rewrite.

This issue produces a written decision with numbers, not a second transport. Building an alternative is a
conditional follow-up.

## Scope

- Take the measured share of `quinn` from the M9-006 tables and the M9-004 report: CPU per tick inside
  `sixm-net`, bytes per client against B6, and the datagram path's allocation count.
- Compare against the alternative that the numbers suggest, argued in the document, not built:
  a raw UDP transport with our own congestion control, `laminar`/`enet`, or keeping `quinn` with a different
  configuration (datagram size, congestion algorithm, send batching).
- Apply the threshold before reading the numbers, so the decision is not fitted to the result. Proposed for
  the owner: replace only if the `quinn` share of the server tick exceeds 10% of B5 at the last-good step, or
  its per-datagram overhead on the client's net thread exceeds 25% of the decode path, or a documented
  correctness gap forces it (for example a relay fallback from M1-006 that quinn cannot serve).
- Written result in [../networking.md](../networking.md): §2 gains the measured paragraph and the decision,
  §7's "M9, transport measurement" row gets its outcome, and open question 1 and 14 are closed or restated.
- An ADR only if the decision is to replace; if the decision is to keep, the net effect is a document change
  plus a sentence in ADR-0016's Consequences so the conditional is discharged rather than left hanging.

## Out of scope

- Building a replacement transport. If the decision is to replace, that is a new issue with its own sizing,
  and it carries the integration test row 25 of [../networking.md#6-tests](../networking.md#6-tests) asks
  for ("the same scenarios on the replacement transport").
- The launcher relay that M1-006 may force ([../networking.md#23-the-dlls-own-network-q1](../networking.md#23-the-dlls-own-network-q1)).
  That is a separate mechanism behind the same trait, and whether it exists is spike 6's answer, not this
  decision's.
- Wire format, protocol version or handshake changes: none of them may move for a transport swap, which is
  the property being tested.
- A benchmark of alternative transports.

## Acceptance criteria

- A decision sentence with a number behind it appears in [../networking.md#2-transport](../networking.md#2-transport):
  keep or replace, the measured share, and the threshold it was compared against.
- The three inputs are quoted from artifacts, not restated: server CPU share from the M9-004 report,
  per-client bytes from the M9-003 `summary.json`, client net-thread cost from the existing datagram bench
  (`send_datagram_1k` <= 400 ns, [../networking.md#6-tests](../networking.md#6-tests)).
- If the decision is "keep", ADR-0016's Consequences carries one line discharging the conditional, and
  [../networking.md#7-spike-dependencies](../networking.md#7-spike-dependencies)'s M9 transport row says
  "measured, kept" so the next reader does not reopen it.
- If the decision is "replace", an ADR with the alternatives table exists, the follow-up issue is named in the
  ADR, and `Transport`'s trait methods are proven sufficient by a note listing what a replacement would need
  that the trait does not expose.
- The M1-006 outcome is reflected: if spike 6 failed and the launcher relay carries client traffic, the
  measured numbers are the relay's, and the document says so.
- No source file other than documentation changes in this issue, unless a configuration constant of `quinn`
  is retuned, in which case the pull request names it and re-runs the benches that guard `sixm-net`.

## Notes / references

- Spikes that can change this issue: M1-006. It decides whether clients speak QUIC to the server directly or
  through a loopback relay in the launcher, which changes what the measured numbers describe; and it is the
  spike that could make the transport question moot by failing before quinn is ever exercised in the wild.
- Open question, for the owner: the threshold. The 10% and 25% above are proposals derived from B5's headroom
  and the decode path's share of the client frame; [../performance.md](../performance.md) sets no number, and
  a decision without a pre-agreed threshold is a preference.
- Open question: whether "replace" is realistic at all in v1. The baseline stack and the congestion-control
  argument in ADR-0016 are strong; the honest function of this spike may be to record that quinn was measured
  and kept, which is still a result and still closes the conditional.
- Cross-check with [../networking.md#open-questions](../networking.md#open-questions) open question 14 (one
  simulation thread versus a second snapshot thread): if the tick's cost is dominated by encoding rather than
  by the socket, the transport is not the answer and this issue should say so before a swap is considered.
- Related: ADR-0016, [../performance.md#budgets](../performance.md#budgets),
  [../performance.md#m9-method-max-players-per-process](../performance.md#m9-method-max-players-per-process).
