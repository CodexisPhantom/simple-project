//! Redemption cache for single-use join-ticket nonces.
//!
//! A server keeps the seen ticket nonces for one ticket lifetime so a second
//! presentation is refused and audited (security.md §7.2). The cache is
//! swept at twice the ticket lifetime, capped at 4096 live entries, and
//! evicts only entries whose ticket has expired; when full of live entries it
//! fails closed with [`ReplayError::CacheFull`].

use std::collections::HashMap;

use thiserror::Error;

use crate::config::Limits;

/// Why a ticket nonce was refused by the redemption cache.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum ReplayError {
    /// The nonce was already presented and its ticket has not expired yet.
    #[error("ticket nonce already redeemed")]
    Replayed,
    /// The cache is at capacity with live entries and will not evict them.
    #[error("redemption cache is full of live entries")]
    CacheFull,
}

/// Seen ticket nonces with their expiry timestamps and a bounded size.
#[derive(Debug, Clone)]
pub struct RedemptionCache {
    capacity: usize,
    sweep_interval_secs: u64,
    entries: HashMap<u128, u64>,
    last_sweep_at: Option<u64>,
}

impl RedemptionCache {
    /// Builds a cache with `capacity` entries and the default sweep interval
    /// (`2 x` the 60 s ticket lifetime).
    pub fn new(capacity: usize) -> Self {
        Self::with_sweep_interval(capacity, Limits::default().redemption_sweep_secs)
    }

    /// Builds a cache from the security limits: capacity, ticket lifetime and
    /// sweep interval.
    pub fn from_limits(limits: &Limits) -> Self {
        Self::with_sweep_interval(
            limits.redemption_cache_capacity,
            limits
                .redemption_sweep_secs
                .max(limits.join_ticket_ttl_secs.saturating_mul(2)),
        )
    }

    /// Builds a cache with an explicit sweep interval in seconds.
    pub fn with_sweep_interval(capacity: usize, sweep_interval_secs: u64) -> Self {
        Self {
            capacity,
            sweep_interval_secs,
            entries: HashMap::new(),
            last_sweep_at: None,
        }
    }

    /// Checks `nonce` and records it as redeemed until `expires_at`.
    ///
    /// A nonce still live at `now` is refused with [`ReplayError::Replayed`].
    /// The cache is swept automatically once the sweep interval has elapsed.
    /// When the cache is full, expired entries are removed first; if it is
    /// still full, the insert is refused with [`ReplayError::CacheFull`]
    /// rather than evicting a live entry.
    pub fn check_and_insert(
        &mut self,
        nonce: u128,
        expires_at: u64,
        now: u64,
    ) -> Result<(), ReplayError> {
        if let Some(existing) = self.entries.get(&nonce).copied() {
            if existing > now {
                return Err(ReplayError::Replayed);
            }
            self.entries.remove(&nonce);
        }

        self.maybe_sweep(now);

        if self.capacity == 0 {
            return Err(ReplayError::CacheFull);
        }
        if self.entries.len() >= self.capacity {
            self.retain_live(now);
            if self.entries.len() >= self.capacity {
                return Err(ReplayError::CacheFull);
            }
        }

        self.entries.insert(nonce, expires_at);
        Ok(())
    }

    /// Removes entries whose ticket expired at or before `now` and returns how
    /// many were swept.
    pub fn sweep(&mut self, now: u64) -> usize {
        self.last_sweep_at = Some(now);
        self.retain_live(now)
    }

    /// Number of live entries tracked by the cache.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the cache holds no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether `nonce` is currently recorded.
    pub fn contains(&self, nonce: &u128) -> bool {
        self.entries.contains_key(nonce)
    }

    fn maybe_sweep(&mut self, now: u64) {
        match self.last_sweep_at {
            None => self.last_sweep_at = Some(now),
            Some(last) if now.saturating_sub(last) >= self.sweep_interval_secs => {
                self.last_sweep_at = Some(now);
                self.retain_live(now);
            }
            Some(_) => {}
        }
    }

    fn retain_live(&mut self, now: u64) -> usize {
        let before = self.entries.len();
        self.entries.retain(|_, expires_at| *expires_at > now);
        before - self.entries.len()
    }
}
