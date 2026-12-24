//! Token buckets over an injected clock.
//!
//! Each key gets one bucket that starts full at the policy's burst, refills at
//! the policy's sustained rate and is swept once idle. The take path is one
//! hash lookup and constant arithmetic, with no allocation in steady state
//! (B8).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use sixm_common::SessionId;
use sixm_telemetry::Clock;

use crate::config::Limits;
use crate::error::{Error, Result};

/// Fixed-point scale of one token, so refill arithmetic is exact integer maths.
const TOKEN_SCALE: u64 = 1_000_000;
const US_PER_SECOND: u64 = 1_000_000;

/// A resource's id within one server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ResourceId(pub u32);

/// A declared event id within one resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EventId(pub u32);

/// What one token bucket is keyed by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BucketKey {
    /// One declared event for one client: per event name, per connection.
    Event {
        /// The declaring resource.
        resource: ResourceId,
        /// The declared event id.
        event: EventId,
        /// The client connection's session.
        client: SessionId,
    },
    /// All inbound events for one client connection (the aggregate bucket).
    Client {
        /// The client connection's session.
        session: SessionId,
    },
    /// The bytes of state that one client's writes send to those who see it.
    State {
        /// The client connection's session.
        session: SessionId,
    },
    /// New join attempts from one peer address.
    Join {
        /// The peer's socket address.
        peer: SocketAddr,
    },
    /// One limit of the central services for one address, account or server.
    Service {
        /// The number the services gave the limit.
        limit: u8,
        /// The start of a hash of whom it is for.
        subject: [u8; 16],
    },
}

/// The token-bucket shape for one key: sustained rate and burst capacity.
///
/// The rate is `permits` in `period_secs`, so that "three an hour" is exact as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RatePolicy {
    /// Permits added in one period.
    pub permits: u32,
    /// Length of the period in seconds; 0 counts as 1.
    pub period_secs: u32,
    /// Maximum permits held at once, and the permits a new bucket starts with.
    pub burst: u32,
}

impl RatePolicy {
    /// Builds a policy with the given sustained rate and burst.
    pub const fn new(rate_per_sec: u32, burst: u32) -> Self {
        Self {
            permits: rate_per_sec,
            period_secs: 1,
            burst,
        }
    }

    /// Builds a policy that admits `permits` at once and gives them back over `period_secs`.
    pub const fn per_period(permits: u32, period_secs: u32) -> Self {
        Self {
            permits,
            period_secs,
            burst: permits,
        }
    }

    /// Builds a policy whose burst is twice its sustained rate (security.md
    /// §5.1).
    pub const fn with_double_burst(rate_per_sec: u32) -> Self {
        Self::new(rate_per_sec, rate_per_sec.saturating_mul(2))
    }
}

#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: u64,
    last_refill_us: i64,
    last_touch_us: i64,
}

fn seconds_to_us(seconds: u64) -> i64 {
    i64::try_from(seconds)
        .unwrap_or(i64::MAX)
        .saturating_mul(US_PER_SECOND as i64)
}

/// One token bucket per [`BucketKey`], with idle buckets swept.
pub struct RateLimiter {
    clock: Arc<dyn Clock>,
    buckets: HashMap<BucketKey, Bucket>,
    idle_timeout_us: i64,
}

impl RateLimiter {
    /// Builds a limiter with [`Limits::default`]'s idle timeout.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self::with_limits(clock, &Limits::default())
    }

    /// Builds a limiter using the idle timeout from `limits`.
    pub fn with_limits(clock: Arc<dyn Clock>, limits: &Limits) -> Self {
        Self {
            clock,
            buckets: HashMap::new(),
            idle_timeout_us: seconds_to_us(limits.rate_bucket_idle_secs),
        }
    }

    /// Takes one permit for `key` under `policy`.
    ///
    /// A new key starts with `policy.burst` permits. The clock is read once;
    /// the bucket refills from elapsed time and clamps at the burst. Refusal
    /// leaves the bucket unchanged and reports the time to the next permit, or
    /// `i64::MAX` when the policy can never produce one (zero rate or burst).
    pub fn take(&mut self, key: BucketKey, policy: &RatePolicy) -> Result<()> {
        self.take_many(key, policy, 1)
    }

    /// The same with `count` permits at once, all or none: what is counted in bytes.
    pub fn take_many(&mut self, key: BucketKey, policy: &RatePolicy, count: u32) -> Result<()> {
        let now = self.clock.monotonic_us().0;
        // A longer period makes a token larger instead of the refill smaller: no rounding.
        let token = u64::from(policy.period_secs.max(1)) * TOKEN_SCALE;
        let capacity = u64::from(policy.burst).saturating_mul(token);
        let rate = u64::from(policy.permits);

        let bucket = self.buckets.entry(key).or_insert_with(|| Bucket {
            tokens: capacity,
            last_refill_us: now,
            last_touch_us: now,
        });

        let elapsed = now.saturating_sub(bucket.last_refill_us);
        if elapsed > 0 {
            let refill = elapsed.unsigned_abs().saturating_mul(rate);
            bucket.tokens = bucket.tokens.saturating_add(refill).min(capacity);
            bucket.last_refill_us = now;
        }
        bucket.last_touch_us = now;

        let wanted = token.saturating_mul(u64::from(count));
        if bucket.tokens >= wanted {
            bucket.tokens -= wanted;
            Ok(())
        } else {
            let missing = wanted - bucket.tokens;
            let retry_after_us = if rate == 0 || capacity < wanted {
                i64::MAX
            } else {
                i64::try_from(missing.div_ceil(rate)).unwrap_or(i64::MAX)
            };
            Err(Error::RateLimited {
                key,
                retry_after_us,
            })
        }
    }

    /// Removes buckets untouched for at least the idle timeout and returns
    /// how many were swept.
    pub fn sweep(&mut self) -> usize {
        let now = self.clock.monotonic_us().0;
        let idle_timeout_us = self.idle_timeout_us;
        let mut swept = 0;
        self.buckets.retain(|_, bucket| {
            if now.saturating_sub(bucket.last_touch_us) >= idle_timeout_us {
                swept += 1;
                false
            } else {
                true
            }
        });
        swept
    }

    /// Number of live buckets.
    pub fn len(&self) -> usize {
        self.buckets.len()
    }

    /// Whether the limiter holds no buckets.
    pub fn is_empty(&self) -> bool {
        self.buckets.is_empty()
    }

    /// Whether a bucket exists for `key`.
    pub fn contains_key(&self, key: &BucketKey) -> bool {
        self.buckets.contains_key(key)
    }
}

#[cfg(test)]
mod tests {
    use super::{RatePolicy, seconds_to_us};

    #[test]
    fn double_burst_policy_is_twice_the_rate() {
        assert_eq!(RatePolicy::with_double_burst(8).burst, 16);
        assert_eq!(RatePolicy::with_double_burst(0).burst, 0);
        assert_eq!(RatePolicy::with_double_burst(u32::MAX).burst, u32::MAX);
    }

    #[test]
    fn seconds_to_us_saturates() {
        assert_eq!(seconds_to_us(0), 0);
        assert_eq!(seconds_to_us(60), 60_000_000);
        assert_eq!(seconds_to_us(u64::MAX), i64::MAX);
    }
}
