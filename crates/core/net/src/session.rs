//! Sessions, admission and the per-IP connection rate bucket.
//!
//! [`SessionRegistry`] owns the admission gate, the active sessions, the 30 s
//! state-retention window after a disconnect and the per-IP connection rate
//! bucket (networking.md §2.4, §3). Half-open stubs, their per-IP/total caps
//! and the handshake timeout are owned by the transport listener
//! ([`crate::quic`]) using [`NetConfig`]'s limits; this module only handles
//! post-handshake admission. It takes the admission decision from an
//! [`AdmissionPolicy`] supplied by the server; `sixm-net` never depends on
//! `sixm-security`.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;
use std::sync::Arc;

use sixm_common::{EntityId, SessionId, Tick};
use sixm_proto::{Hello, Incompatible, RejectCode};
use sixm_telemetry::Clock;
use thiserror::Error;

use crate::auth::{AdmissionMode, TokenVerifier, VerifiedIdentity};
use crate::config::NetConfig;

/// Seconds a disconnected session keeps its state for a rejoin (networking.md §3).
pub const SESSION_RETENTION_SECS: u64 = 30;
/// New connections allowed per source IP per minute (§2.4).
pub const CONNECTIONS_PER_MINUTE_PER_IP: u32 = 10;

const US_PER_SECOND: i64 = 1_000_000;
const US_PER_MINUTE: i64 = 60 * US_PER_SECOND;
/// Fixed-point scale of one token: one minute of microseconds matches the
/// per-minute refill window, so `elapsed_us * rate_per_min` is an exact number
/// of scale units per microsecond with no truncated remainder.
const TOKEN_SCALE: i64 = US_PER_MINUTE;
/// Idle age after which an untouched join bucket is swept; equals the refill
/// window so an idle bucket is always full as well.
const JOIN_BUCKET_IDLE_US: i64 = US_PER_MINUTE;
/// Tracked join buckets above which a new source IP first sweeps full/idle
/// entries, bounding memory even when the server does not call `sweep`.
const JOIN_BUCKET_HIGH_WATER: usize = 1024;

/// A per-server player identifier assigned on admission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlayerId(pub u32);

/// A client build identity compared when `require_same_build` is enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BuildId {
    /// PE timestamp from build data.
    pub timestamp: u32,
    /// Truncated image hash from build data.
    pub hash: u64,
}

impl BuildId {
    /// Builds a build id from the two fields carried by `Hello`.
    pub const fn from_hello(hello: &Hello) -> Self {
        Self {
            timestamp: hello.game_build_timestamp,
            hash: hello.game_build_hash,
        }
    }
}

impl FromStr for BuildId {
    type Err = InvalidBuildId;

    /// Parses the id of a build data file: `<timestamp>-<hash as 16 hex digits>` (ADR-0022).
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let parse = || {
            let (timestamp, hash) = text.split_once('-')?;
            if hash.len() != 16 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return None;
            }
            Some(Self {
                timestamp: timestamp.parse().ok()?,
                hash: u64::from_str_radix(hash, 16).ok()?,
            })
        };
        parse().ok_or_else(|| InvalidBuildId(text.to_owned()))
    }
}

/// A string that is not a build data id.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("`{0}` is not a game build id such as 1794606036-7e4cf638cd8febe3")]
pub struct InvalidBuildId(String);

/// Why `try_admit` refused a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rejection {
    /// Protocol, bitcode or build-data schema mismatch.
    Protocol(Incompatible),
    /// The `Hello` does not follow the fixed layout.
    Malformed(sixm_proto::Error),
    /// All player slots are occupied.
    Capacity {
        /// Effective player capacity that refused the join.
        limit: u16,
    },
    /// Game build differs from the server's.
    Build {
        /// Client build.
        client: BuildId,
        /// Server build.
        server: BuildId,
    },
    /// Join ticket or developer-mode auth was rejected.
    Auth,
    /// The player is on the ban list of this server (services.md §4.1).
    Banned {
        /// What the operator wrote.
        reason: String,
        /// Unix seconds, 0 for a ban without an end.
        expires_at: u64,
    },
}

impl Rejection {
    /// The wire reject code for this refusal (`0x10`..=`0x14`).
    pub const fn reject_code(&self) -> RejectCode {
        match self {
            Self::Protocol(_) | Self::Malformed(_) => RejectCode::Protocol,
            Self::Capacity { .. } => RejectCode::Capacity,
            Self::Build { .. } => RejectCode::Build,
            Self::Auth => RejectCode::Auth,
            Self::Banned { .. } => RejectCode::Banned,
        }
    }

    /// The 16-bit reject code carried by `Reject` and `CONNECTION_CLOSE`.
    pub const fn wire_code(&self) -> u16 {
        self.reject_code().wire()
    }

    /// The `CONNECTION_CLOSE` code; it matches the `Reject` code by design.
    pub const fn close_code(&self) -> u16 {
        self.wire_code()
    }
}

/// Accept-time refusal from the per-IP connection bucket (§2.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionRefusal {
    /// The source IP used its 10 connections for the current minute.
    RateLimited {
        /// Microseconds until one more connection permit is available.
        retry_after_us: i64,
    },
}

/// The admission decision `sixm-server` supplies to [`SessionRegistry`].
///
/// Implemented by `sixm_security::admission`, which owns the mode-specific
/// capacity arithmetic; the handshake owns the order of the checks.
pub trait AdmissionPolicy: Send + Sync {
    /// The active admission mode, used to choose credential handling.
    fn mode(&self) -> AdmissionMode;

    /// Effective player capacity; `None` means uncapped.
    fn capacity(&self) -> Option<usize>;

    /// Checks whether `identity` may be admitted with `players` active.
    fn admit(&self, identity: &VerifiedIdentity, players: usize) -> Result<(), Rejection>;
}

/// An active player session (networking.md §3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// Session identifier, unique for this server process.
    pub id: SessionId,
    /// Player identity assigned on admission.
    pub player: PlayerId,
    /// Entities spawned for this player.
    pub entities: Vec<EntityId>,
    /// Hash of the admitted credential; never the credential itself.
    pub token_hash: u64,
    /// Last tick the session was observed at.
    pub last_seen_tick: Tick,
}

/// The result of a successful [`SessionRegistry::try_admit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Admission {
    /// The freshly allocated session.
    pub session: Session,
    /// The identity established from the `Hello`.
    pub identity: VerifiedIdentity,
    /// The session in which the same player left less than 30 s ago. It is not kept any longer:
    /// the new one takes its place.
    pub previous: Option<SessionId>,
}

#[derive(Debug, Clone)]
struct RetainedSession {
    session: Session,
    removed_at_us: i64,
}

#[derive(Debug, Clone, Copy)]
struct JoinBucket {
    tokens: i64,
    last_refill_us: i64,
    last_touch_us: i64,
}

/// Active and retained sessions and the per-IP connection bucket.
pub struct SessionRegistry {
    config: NetConfig,
    verifier: Box<dyn TokenVerifier>,
    policy: Box<dyn AdmissionPolicy>,
    clock: Arc<dyn Clock>,
    next_session: u32,
    next_player: u32,
    active: HashMap<SessionId, Session>,
    retained: HashMap<SessionId, RetainedSession>,
    join_buckets: HashMap<IpAddr, JoinBucket>,
}

impl SessionRegistry {
    /// Builds a registry over the given config, verifier, policy and clock.
    pub fn new(
        config: NetConfig,
        verifier: Box<dyn TokenVerifier>,
        policy: Box<dyn AdmissionPolicy>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            config,
            verifier,
            policy,
            clock,
            next_session: 1,
            next_player: 1,
            active: HashMap::new(),
            retained: HashMap::new(),
            join_buckets: HashMap::new(),
        }
    }

    /// The network settings the registry was built with.
    pub fn config(&self) -> &NetConfig {
        &self.config
    }

    /// Effective player capacity from the admission policy.
    pub fn capacity(&self) -> Option<usize> {
        self.policy.capacity()
    }

    /// Number of admitted sessions currently holding a player slot.
    pub fn len(&self) -> usize {
        self.active.len()
    }

    /// Whether no admitted session is active.
    pub fn is_empty(&self) -> bool {
        self.active.is_empty()
    }

    /// Number of disconnected sessions still inside the 30 s retention window.
    pub fn retained_len(&self) -> usize {
        self.retained.len()
    }

    /// Number of per-IP connection buckets currently tracked.
    pub fn join_bucket_count(&self) -> usize {
        self.join_buckets.len()
    }

    /// The active session with `id`, if any.
    pub fn session(&self, id: SessionId) -> Option<&Session> {
        self.active.get(&id)
    }

    /// A disconnected session still inside its retention window.
    pub fn retained_session(&self, id: SessionId) -> Option<&Session> {
        self.retained.get(&id).map(|entry| &entry.session)
    }

    /// Charges one connection permit for `ip`.
    ///
    /// Half-open stub caps and the handshake timeout are enforced by the
    /// transport accept gate ([`crate::quic`]); this bucket only limits how
    /// many new connections one source IP may open per minute.
    pub fn check_join_rate(&mut self, ip: IpAddr) -> Result<(), ConnectionRefusal> {
        let now = self.now_us();
        if self.join_buckets.len() >= JOIN_BUCKET_HIGH_WATER && !self.join_buckets.contains_key(&ip)
        {
            self.sweep_join_buckets_at(now);
        }
        self.take_join_token(ip, now)
    }

    /// Admits a peer from its `Hello`.
    ///
    /// The token verifier runs first, then the admission policy: its bans, then its
    /// capacity. A rejection never allocates a session or entity.
    pub fn try_admit(&mut self, hello: &Hello, peer: SocketAddr) -> Result<Admission, Rejection> {
        let mode = self.policy.mode();
        let identity = self.verifier.verify(hello, mode).map_err(|refusal| {
            // The peer only hears that it was refused.
            tracing::warn!(%peer, reason = refusal.label(), "credential refused");
            Rejection::Auth
        })?;
        let players = self.active.len();
        self.policy.admit(&identity, players)?;

        let session_id = SessionId(self.next_session);
        self.next_session = self.next_session.wrapping_add(1).max(1);
        let token_hash = token_hash(&identity);
        let previous = self.take_retained(&identity, token_hash);
        let player = previous.as_ref().map_or_else(
            || {
                let player = PlayerId(self.next_player);
                self.next_player = self.next_player.wrapping_add(1).max(1);
                player
            },
            |session| session.player,
        );

        let session = Session {
            id: session_id,
            player,
            entities: Vec::new(),
            token_hash,
            last_seen_tick: Tick(0),
        };
        self.active.insert(session_id, session.clone());
        Ok(Admission {
            session,
            identity,
            previous: previous.map(|session| session.id),
        })
    }

    /// The newest session `identity` left within the retention window.
    fn take_retained(&mut self, identity: &VerifiedIdentity, token_hash: u64) -> Option<Session> {
        if identity.name.is_none() && identity.account.is_none() {
            // Everyone without an identity has the same hash.
            return None;
        }
        // An old entry may still wait for the next sweep.
        self.sweep_retained();
        let same = self.retained.values().map(|retained| &retained.session);
        let id = same
            .filter(|session| session.token_hash == token_hash)
            .map(|session| session.id)
            .max()?;
        self.retained.remove(&id).map(|retained| retained.session)
    }

    /// Records the tick an active session was last heard from.
    pub fn touch(&mut self, id: SessionId, tick: Tick) {
        if let Some(session) = self.active.get_mut(&id) {
            session.last_seen_tick = tick;
        }
    }

    /// Removes an active session and keeps its state for 30 s.
    ///
    /// The slot is freed immediately: only admitted sessions count toward
    /// `PlayerCount`, so a reconnect storm cannot lock a full server out.
    pub fn remove(&mut self, id: SessionId) -> Option<Session> {
        let session = self.active.remove(&id)?;
        let now = self.now_us();
        self.retained.insert(
            id,
            RetainedSession {
                session: session.clone(),
                removed_at_us: now,
            },
        );
        Some(session)
    }

    /// Drops retained sessions older than the 30 s retention window.
    pub fn sweep_retained(&mut self) -> usize {
        let now = self.now_us();
        let retention_us = seconds_to_us(SESSION_RETENTION_SECS);
        let before = self.retained.len();
        self.retained
            .retain(|_, entry| now.saturating_sub(entry.removed_at_us) < retention_us);
        before - self.retained.len()
    }

    /// Sweeps full/idle join buckets and expired retained sessions together.
    pub fn sweep(&mut self) -> (usize, usize) {
        let now = self.now_us();
        (self.sweep_join_buckets_at(now), self.sweep_retained())
    }

    fn sweep_join_buckets_at(&mut self, now: i64) -> usize {
        let before = self.join_buckets.len();
        self.join_buckets.retain(|_, bucket| {
            refill_join_bucket(bucket, now);
            let full = bucket.tokens >= join_bucket_capacity();
            let idle = now.saturating_sub(bucket.last_touch_us) >= JOIN_BUCKET_IDLE_US;
            !(full || idle)
        });
        before - self.join_buckets.len()
    }

    fn now_us(&self) -> i64 {
        self.clock.monotonic_us().0
    }

    fn take_join_token(&mut self, ip: IpAddr, now: i64) -> Result<(), ConnectionRefusal> {
        let capacity = join_bucket_capacity();
        let bucket = self.join_buckets.entry(ip).or_insert(JoinBucket {
            tokens: capacity,
            last_refill_us: now,
            last_touch_us: now,
        });

        refill_join_bucket(bucket, now);
        bucket.last_touch_us = now;

        if bucket.tokens >= TOKEN_SCALE {
            bucket.tokens -= TOKEN_SCALE;
            Ok(())
        } else {
            let missing = TOKEN_SCALE - bucket.tokens;
            let units_per_minute =
                i128::from(CONNECTIONS_PER_MINUTE_PER_IP) * i128::from(TOKEN_SCALE);
            let numerator = i128::from(missing) * i128::from(US_PER_MINUTE);
            let retry_after_us = (numerator + units_per_minute - 1) / units_per_minute;
            Err(ConnectionRefusal::RateLimited {
                retry_after_us: i64::try_from(retry_after_us).unwrap_or(i64::MAX),
            })
        }
    }
}

fn join_bucket_capacity() -> i64 {
    i64::from(CONNECTIONS_PER_MINUTE_PER_IP) * TOKEN_SCALE
}

fn refill_join_bucket(bucket: &mut JoinBucket, now: i64) {
    let elapsed = now.saturating_sub(bucket.last_refill_us);
    if elapsed > 0 {
        // With TOKEN_SCALE == US_PER_MINUTE this is exact for every whole
        // microsecond: rate_per_min * TOKEN_SCALE / US_PER_MINUTE == rate_per_min.
        let refill = i128::from(elapsed) * i128::from(CONNECTIONS_PER_MINUTE_PER_IP);
        let capacity = i128::from(join_bucket_capacity());
        bucket.tokens = i64::try_from((i128::from(bucket.tokens) + refill).min(capacity))
            .unwrap_or_else(|_| join_bucket_capacity());
        bucket.last_refill_us = now;
    }
}

fn seconds_to_us(seconds: u64) -> i64 {
    i64::try_from(seconds)
        .unwrap_or(i64::MAX)
        .saturating_mul(US_PER_SECOND)
}

fn token_hash(identity: &VerifiedIdentity) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0000_0100_0000_01B3;
    let mut hash = FNV_OFFSET;
    if let Some(name) = &identity.name {
        for byte in name.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(FNV_PRIME);
        }
    }
    if let Some(account) = identity.account {
        for byte in account.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(FNV_PRIME);
        }
    }
    hash
}
