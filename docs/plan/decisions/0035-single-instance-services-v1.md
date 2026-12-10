# ADR-0035: Single-instance services in v1; multi-instance is Later

## Status
Accepted

## Context
Rate-limit counters in [services.md §8](../services.md#8-rate-limits-and-abuse-controls) are
in-process, and heartbeat capacity (§6.2) assumes one PostgreSQL. M8-009/M8-010 deferred the
shared-store and sharding design to "M9", but no M9 issue covered it — a deferral to nowhere.
A decision and its triggers are needed before M8 builds against in-process counters.

## Decision
V1 runs **one** `sixm-services` instance. The supported envelope is 2,000 listed servers
(the §6.2 initial target); measured headroom to 20,000 servers is recorded by M8-010, not
promised. Multi-instance operation (shared rate-limit store, listing/heartbeat sharding) is
**Later scope**, entered only when a trigger fires, checked in M9-012:

- listed servers exceed 20,000 (heartbeats 667/s — still not the wall; see below), or
- browse p99 breaches 100 ms at the §7 load (20,000 listings × 230 B = 4.6 MB per unfiltered
  scan path makes browse, not heartbeat, the likelier first wall), or
- an availability requirement appears that one instance cannot meet (the §13 runbook is
  restart-and-restore, not failover).

Arithmetic at the envelope: 2,000 servers = 66.7 heartbeats/s, ≈69 GB/month ingress, single-row
updates two orders of magnitude below one PostgreSQL; 500 launchers browsing every 30 s =
16.7 req/s × 12 KB ≈ 530 GB/month, the largest single flow and a hosting cost, not a compute
one. Nothing at 10× the target size saturates CPU or DB before network egress does.

## Consequences
- M8-009's in-process counters, M8-006's single-row heartbeat and M8-010's load test are
  correct as designed; no shared store is built speculatively.
- M9-012 owns the trigger check against M8-010's recorded numbers. If no trigger fires, it
  records "Later" with the numbers and closes.
- Multi-instance central services (shared rate-limit store, sharding) are L11 in
  [ADR-0014](0014-later-scope.md).

## Alternatives rejected
- Build the shared rate-limit store in M8: a Redis/PostgreSQL-counter design sized for a
  load that may never exist, on the critical path of every route, for a two-person team.
- Defer to M9 with no decision (status quo): M8 would have built in-process counters while
  quietly assuming M9 replaces them, with no capacity number to design against.
