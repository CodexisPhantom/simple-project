//! Audit records and their per-key rate-limited emitter.
//!
//! An attacker can trigger refusals at will, so a refusal or suspicious event
//! produces at most one record per `(kind, subject)` per interval (security.md
//! §3 Data). Suppressed occurrences are counted into the next emitted record.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use sixm_common::SessionId;
use sixm_telemetry::Clock;

use crate::config::Limits;
use crate::rate::ResourceId;

const US_PER_SECOND: u64 = 1_000_000;

/// The class of an audit event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuditKind {
    /// A rate limit refused a message.
    RateLimit,
    /// A payload failed schema validation.
    SchemaViolation,
    /// A join ticket nonce was presented twice.
    TicketReplay,
    /// A capability check refused a call.
    CapabilityDenied,
    /// A banned player tried to join.
    Banned,
    /// Other suspicious behaviour.
    Suspicious,
}

/// Who or what an audit record is keyed by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuditSubject {
    /// A connection or player session.
    Session(SessionId),
    /// A peer address, before identity is known.
    Peer(SocketAddr),
    /// An account, once its ticket is verified.
    Account(u128),
    /// A resource whose script tried something.
    Resource(ResourceId),
}

/// One log-only audit record, never sent on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuditRecord<'a> {
    /// The class of event.
    pub kind: AuditKind,
    /// The subject the rate limit is keyed by.
    pub subject: AuditSubject,
    /// The resource involved, when one is known.
    pub resource: Option<&'a str>,
    /// Human-readable detail for the log line.
    pub detail: &'a str,
    /// Occurrences represented by this emitted record (at least one).
    pub count: u32,
}

impl<'a> AuditRecord<'a> {
    /// Builds a record for one occurrence.
    pub const fn new(
        kind: AuditKind,
        subject: AuditSubject,
        resource: Option<&'a str>,
        detail: &'a str,
    ) -> Self {
        Self {
            kind,
            subject,
            resource,
            detail,
            count: 1,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Window {
    last_emitted_us: i64,
    suppressed: u32,
}

fn seconds_to_us(seconds: u64) -> i64 {
    i64::try_from(seconds)
        .unwrap_or(i64::MAX)
        .saturating_mul(US_PER_SECOND as i64)
}

/// Rate-limits audit records to one emission per `(kind, subject)` per
/// interval and folds suppressed occurrences into the next record's count.
pub struct AuditEmitter {
    clock: Arc<dyn Clock>,
    interval_us: i64,
    windows: HashMap<(AuditKind, AuditSubject), Window>,
}

impl AuditEmitter {
    /// Builds an emitter with [`Limits::default`]'s audit interval.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self::with_limits(clock, &Limits::default())
    }

    /// Builds an emitter using the audit interval from `limits`.
    pub fn with_limits(clock: Arc<dyn Clock>, limits: &Limits) -> Self {
        Self {
            clock,
            interval_us: seconds_to_us(limits.audit_interval_secs),
            windows: HashMap::new(),
        }
    }

    /// Records `record`, returning it only when this key may emit now.
    ///
    /// Within one interval for `(kind, subject)` the call returns `None` and
    /// increments the suppressed count; the next emitted record carries that
    /// count in [`AuditRecord::count`].
    pub fn emit<'a>(&mut self, mut record: AuditRecord<'a>) -> Option<AuditRecord<'a>> {
        let now = self.clock.monotonic_us().0;
        let key = (record.kind, record.subject);
        let Some(window) = self.windows.get_mut(&key) else {
            self.windows.insert(
                key,
                Window {
                    last_emitted_us: now,
                    suppressed: 0,
                },
            );
            return Some(record);
        };

        if now.saturating_sub(window.last_emitted_us) < self.interval_us {
            window.suppressed = window.suppressed.saturating_add(1);
            return None;
        }

        let suppressed = std::mem::take(&mut window.suppressed);
        window.last_emitted_us = now;
        record.count = record.count.saturating_add(suppressed);
        Some(record)
    }

    /// Removes windows whose interval has elapsed and returns how many were
    /// swept.
    pub fn sweep(&mut self) -> usize {
        let now = self.clock.monotonic_us().0;
        let interval_us = self.interval_us;
        let mut swept = 0;
        self.windows.retain(|_, window| {
            if now.saturating_sub(window.last_emitted_us) >= interval_us {
                swept += 1;
                false
            } else {
                true
            }
        });
        swept
    }
}

#[cfg(test)]
mod tests {
    use super::seconds_to_us;

    #[test]
    fn audit_interval_conversion_saturates() {
        assert_eq!(seconds_to_us(5), 5_000_000);
        assert_eq!(seconds_to_us(u64::MAX), i64::MAX);
    }
}
