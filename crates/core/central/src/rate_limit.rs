//! How often one address, account or server may ask, and how many passwords are hashed at once.
//!
//! The numbers are the table of services.md §8. One layer in front of all routes charges the
//! address; the handlers charge an account or a server, once they know that it is the one that asks.
//! The address is the peer of the socket: the services end TLS themselves, so nobody in front of
//! them may speak for another address, and `X-Forwarded-For` is not read.

use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::extract::{ConnectInfo, MatchedPath, Request, State};
use axum::http::{Extensions, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};
use sixm_security::{BucketKey, Error as SecurityError, Limits, RateLimiter, RatePolicy};
use sixm_telemetry::clock::Clock;
use sixm_telemetry::metrics::{Counter, Gauge};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::MissedTickBehavior;

use crate::account::json_error;
use crate::app::AppState;
use crate::metrics::Metrics;
use crate::{Error, Result};

const MINUTE: u32 = 60;
const HOUR: u32 = 60 * MINUTE;
const DAY: u32 = 24 * HOUR;

/// Each limit there is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Limit {
    /// Every route together, for an address.
    Address,
    AccountsHour,
    AccountsDay,
    LoginAddress,
    LoginAccount,
    Refresh,
    Revoke,
    TicketAddress,
    TicketAccount,
    Register,
    /// Servers that were never on the list, for an address.
    NewServer,
    Heartbeat,
    Browse,
    Verify,
    ResetAddress,
    ResetAccount,
    ReportsHour,
    ReportsDay,
    ServerReportAccount,
    ServerReportAddress,
}

impl Limit {
    /// How many, in how many seconds.
    const fn policy(self) -> RatePolicy {
        let (permits, period_secs) = match self {
            Self::Address => (300, MINUTE),
            Self::AccountsHour => (3, HOUR),
            Self::AccountsDay => (10, DAY),
            Self::LoginAddress => (30, HOUR),
            Self::LoginAccount => (5, 15 * MINUTE),
            Self::Refresh => (60, HOUR),
            Self::Revoke => (30, HOUR),
            Self::TicketAddress => (60, MINUTE),
            Self::TicketAccount => (20, MINUTE),
            Self::Register => (10, HOUR),
            Self::NewServer => (10, DAY),
            Self::Heartbeat => (6, MINUTE),
            Self::Browse => (60, MINUTE),
            Self::Verify | Self::ResetAddress => (10, HOUR),
            Self::ResetAccount => (3, HOUR),
            Self::ReportsHour => (5, HOUR),
            Self::ReportsDay => (10, DAY),
            Self::ServerReportAccount => (5, DAY),
            Self::ServerReportAddress => (20, DAY),
        };
        RatePolicy::per_period(permits, period_secs)
    }

    /// The limits of a route for the address that asks, next to [`Limit::Address`].
    fn of_route(method: &Method, route: &str) -> &'static [Self] {
        match (method.as_str(), route) {
            ("POST", "/v1/accounts") => &[Self::AccountsHour, Self::AccountsDay],
            ("POST", "/v1/accounts/verify") => &[Self::Verify],
            ("POST", "/v1/sessions") => &[Self::LoginAddress],
            ("POST", "/v1/join-tickets") => &[Self::TicketAddress],
            ("POST", "/v1/server-reports") => &[Self::ServerReportAddress],
            ("GET" | "HEAD", "/v1/servers" | "/v1/servers/{id}") => &[Self::Browse],
            _ => &[],
        }
    }
}

/// The answer to one request too many.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Limited {
    retry_after_secs: u64,
}

impl IntoResponse for Limited {
    fn into_response(self) -> Response {
        let mut response = json_error(StatusCode::TOO_MANY_REQUESTS, "rate_limited");
        let headers = response.headers_mut();
        headers.insert(header::RETRY_AFTER, self.retry_after_secs.into());
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        response
    }
}

/// The counts of this process (ADR-0035).
#[derive(Clone)]
pub(crate) struct Limiter {
    /// One for limits of up to a minute, an hour and a day. Each forgets who was silent for that
    /// long: by then the limit is whole again, and a stranger costs memory no longer than that.
    counts: Arc<[(u32, Mutex<RateLimiter>); 3]>,
}

impl Limiter {
    pub(crate) fn new(clock: Arc<dyn Clock>) -> Self {
        let counts = [MINUTE, HOUR, DAY].map(|period_secs| {
            let limits = Limits {
                rate_bucket_idle_secs: period_secs.into(),
                ..Limits::default()
            };
            let counts = RateLimiter::with_limits(Arc::clone(&clock), &limits);
            (period_secs, Mutex::new(counts))
        });
        Self {
            counts: Arc::new(counts),
        }
    }

    /// Counts one request of `subject`, or says when the next one is good.
    pub(crate) fn take(
        &self,
        limit: Limit,
        subject: impl AsRef<[u8]>,
    ) -> std::result::Result<(), Limited> {
        let policy = limit.policy();
        let hash = Sha256::digest(subject);
        let key = BucketKey::Service {
            limit: limit as u8,
            subject: std::array::from_fn(|at| hash[at]),
        };
        let [minute, hour, day] = &*self.counts;
        let (_, counts) = [minute, hour]
            .into_iter()
            .find(|(period_secs, _)| policy.period_secs <= *period_secs)
            .unwrap_or(day);
        let Err(refusal) = locked(counts).take(key, &policy) else {
            return Ok(());
        };
        let wait_us = match refusal {
            SecurityError::RateLimited { retry_after_us, .. } => retry_after_us,
            _ => 0,
        };
        Err(Limited {
            retry_after_secs: wait_us.unsigned_abs().div_ceil(1_000_000).max(1),
        })
    }

    /// Forgets the silent ones until the task is dropped with the runtime.
    pub(crate) async fn sweep_forever(self) {
        let mut ticks = tokio::time::interval(Duration::from_secs(MINUTE.into()));
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            for (_, counts) in &*self.counts {
                locked(counts).sweep();
            }
        }
    }
}

/// A count is right between any two statements, so a panic elsewhere does not spoil it.
fn locked(counts: &Mutex<RateLimiter>) -> MutexGuard<'_, RateLimiter> {
    counts.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whom a limit for an address counts: the address, or the /64 of IPv6, which one line has whole.
fn subject(peer: IpAddr) -> [u8; 16] {
    match peer.to_canonical() {
        IpAddr::V4(ip) => ip.to_ipv6_mapped().octets(),
        IpAddr::V6(ip) => Ipv6Addr::from_bits(ip.to_bits() & (u128::MAX << 64)).octets(),
    }
}

/// Whom a request counts for. Without a peer, which only happens in tests, all share one count.
pub(crate) fn asking(extensions: &Extensions) -> [u8; 16] {
    let peer = extensions.get::<ConnectInfo<SocketAddr>>();
    peer.map_or([0; 16], |peer| subject(peer.0.ip()))
}

/// Charges the address that asks, in front of every route.
pub(crate) async fn by_address(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let subject = asking(request.extensions());
    let route = request.extensions().get::<MatchedPath>();
    let limits = route.map_or(&[][..], |route| {
        Limit::of_route(request.method(), route.as_str())
    });
    for &limit in [Limit::Address].iter().chain(limits) {
        if let Err(limited) = state.limiter.take(limit, subject) {
            return limited.into_response();
        }
    }
    next.run(request).await
}

/// The right to hash a password. Each hash takes a core and much memory, so there are `2 x cores`.
#[derive(Clone)]
pub(crate) struct HashSlots {
    free: Arc<Semaphore>,
    /// How many are in use.
    in_use: Gauge,
    /// How often there was none.
    busy: Counter,
}

/// One slot; it is free again when this drops.
pub(crate) struct Slot {
    _permit: OwnedSemaphorePermit,
    in_use: Gauge,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.in_use.add(-1);
    }
}

impl HashSlots {
    pub(crate) fn new(metrics: &Metrics) -> Self {
        let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        Self {
            free: Arc::new(Semaphore::new(cores.saturating_mul(2))),
            in_use: metrics.password_hashes,
            busy: metrics.password_busy,
        }
    }

    fn take(&self) -> Option<Slot> {
        let permit = Arc::clone(&self.free).try_acquire_owned().ok()?;
        self.in_use.add(1);
        Some(Slot {
            _permit: permit,
            in_use: self.in_use,
        })
    }

    /// Runs `hash` on a thread for slow work, or returns `None` when every slot is in use.
    pub(crate) async fn run<T: Send + 'static>(
        &self,
        hash: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Option<Result<T>> {
        let Some(slot) = self.take() else {
            self.busy.add(1);
            return None;
        };
        let done = tokio::task::spawn_blocking(move || {
            let _slot = slot;
            hash()
        });
        let failed = |error: tokio::task::JoinError| Err(Error::PasswordHash(error.to_string()));
        Some(done.await.unwrap_or_else(failed))
    }

    /// Every free slot.
    #[cfg(test)]
    pub(crate) fn take_all(&self) -> Vec<Slot> {
        std::iter::from_fn(|| self.take()).collect()
    }
}

#[cfg(test)]
mod tests;
