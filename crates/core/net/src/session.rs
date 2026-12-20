//! Sessions, admission and the pre-admission transport abuse bounds.
//!
//! [`SessionRegistry`] owns the admission gate, the active sessions, the 30 s
//! state-retention window after a disconnect, the half-open stub registry and
//! the per-IP connection bucket (networking.md §2.4, §3). It takes the
//! admission decision from a [`AdmissionPolicy`] supplied by the server;
//! `sixm-net` never depends on `sixm-security`.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use sixm_common::{EntityId, SessionId, Tick};
use sixm_proto::{Hello, Incompatible, RejectCode};
use sixm_telemetry::Clock;

use crate::auth::{AdmissionMode, TokenVerifier, VerifiedIdentity};
use crate::config::NetConfig;

/// Seconds a disconnected session keeps its state for a rejoin (networking.md §3).
pub const SESSION_RETENTION_SECS: u64 = 30;
/// Seconds a half-open connection may hold a stub before it is closed (§2.4).
pub const HANDSHAKE_TIMEOUT_SECS: u64 = 5;
/// Half-open stubs allowed from one source IP (§2.4).
pub const MAX_STUBS_PER_IP: usize = 8;
/// Fixed ceiling of one half-open stub, in bytes (§2.4: `Hello` buffer plus record).
pub const STUB_MAX_BYTES: usize = 8 * 1024;
/// New connections allowed per source IP per minute (§2.4).
pub const CONNECTIONS_PER_MINUTE_PER_IP: u32 = 10;
/// `capacity * 2 + 16` slack for churn is added to the total stub cap (§2.4).
pub const STUB_CAP_MULTIPLIER: usize = 2;
/// Constant slack in the total stub cap (§2.4).
pub const STUB_CAP_SLACK: usize = 16;

const US_PER_SECOND: i64 = 1_000_000;
const US_PER_MINUTE: i64 = 60 * US_PER_SECOND;
const TOKEN_SCALE: i64 = 1_000_000;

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

/// Why `try_admit` refused a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rejection {
    /// Protocol, bitcode or build-data schema mismatch.
    Protocol(Incompatible),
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
    /// Client is banned (produced by the M8 ban list).
    Banned,
}

impl Rejection {
    /// The wire reject code for this refusal (`0x10`..=`0x14`).
    pub const fn reject_code(&self) -> RejectCode {
        match self {
            Self::Protocol(_) => RejectCode::Protocol,
            Self::Capacity { .. } => RejectCode::Capacity,
            Self::Build { .. } => RejectCode::Build,
            Self::Auth => RejectCode::Auth,
            Self::Banned => RejectCode::Banned,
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

/// Accept-time refusal before any `Hello` bytes are read (§2.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionRefusal {
    /// The source IP used its 10 connections for the current minute.
    RateLimited {
        /// Microseconds until one more connection permit is available.
        retry_after_us: i64,
    },
    /// The source IP already holds [`MAX_STUBS_PER_IP`] half-open stubs.
    PerIpStubCap,
    /// The registry holds its total half-open stub capacity.
    TotalStubCap,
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

    /// Checks whether one more player may be admitted with `players` active.
    fn admit(&self, hello: &Hello, players: usize) -> Result<(), Rejection>;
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
}

#[derive(Debug, Clone)]
struct RetainedSession {
    session: Session,
    removed_at_us: i64,
}

#[derive(Debug, Clone, Copy)]
struct Stub {
    peer: SocketAddr,
    ip: IpAddr,
    opened_at_us: i64,
}

#[derive(Debug, Clone, Copy)]
struct JoinBucket {
    tokens: i64,
    last_refill_us: i64,
}

/// Active and retained sessions, stubs and the per-IP connection bucket.
pub struct SessionRegistry {
    config: NetConfig,
    verifier: Box<dyn TokenVerifier>,
    policy: Box<dyn AdmissionPolicy>,
    clock: Arc<dyn Clock>,
    next_session: u32,
    next_player: u32,
    active: HashMap<SessionId, Session>,
    retained: HashMap<SessionId, RetainedSession>,
    stubs: Vec<Stub>,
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
            stubs: Vec::new(),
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

    /// Total half-open stubs allowed: `2 x capacity + 16`.
    pub fn max_stubs(&self) -> usize {
        let capacity = self
            .policy
            .capacity()
            .unwrap_or_else(|| usize::from(self.config.max_players.max(1)));
        capacity
            .saturating_mul(STUB_CAP_MULTIPLIER)
            .saturating_add(STUB_CAP_SLACK)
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

    /// The active session with `id`, if any.
    pub fn session(&self, id: SessionId) -> Option<&Session> {
        self.active.get(&id)
    }

    /// A disconnected session still inside its retention window.
    pub fn retained_session(&self, id: SessionId) -> Option<&Session> {
        self.retained.get(&id).map(|entry| &entry.session)
    }

    /// Number of live half-open stubs across all source IPs.
    pub fn stub_count(&self) -> usize {
        self.stubs.len()
    }

    /// Number of live half-open stubs for one source IP.
    pub fn stub_count_for_ip(&self, ip: IpAddr) -> usize {
        self.stubs.iter().filter(|stub| stub.ip == ip).count()
    }

    /// Accept-time gate: takes a connection permit and opens a half-open stub.
    ///
    /// The per-IP connection bucket is charged first, then the per-IP stub
    /// cap and the total stub cap are enforced. Refusals allocate no stub.
    pub fn open_stub(&mut self, peer: SocketAddr) -> Result<(), ConnectionRefusal> {
        let now = self.now_us();
        self.sweep_stubs_at(now);
        self.take_join_token(peer.ip(), now)?;

        if self.stub_count_for_ip(peer.ip()) >= MAX_STUBS_PER_IP {
            return Err(ConnectionRefusal::PerIpStubCap);
        }
        if self.stubs.len() >= self.max_stubs() {
            return Err(ConnectionRefusal::TotalStubCap);
        }
        self.stubs.push(Stub {
            peer,
            ip: peer.ip(),
            opened_at_us: now,
        });
        Ok(())
    }

    /// Frees one half-open stub for `peer` (close or timeout before `Hello`).
    pub fn close_stub(&mut self, peer: SocketAddr) -> bool {
        if let Some(index) = self.stubs.iter().position(|stub| stub.peer == peer) {
            self.stubs.swap_remove(index);
            true
        } else {
            false
        }
    }

    /// Removes stubs older than the 5 s handshake timeout and returns how many
    /// were swept.
    pub fn sweep_stubs(&mut self) -> usize {
        let now = self.now_us();
        self.sweep_stubs_at(now)
    }

    fn sweep_stubs_at(&mut self, now: i64) -> usize {
        let timeout_us = seconds_to_us(HANDSHAKE_TIMEOUT_SECS);
        let before = self.stubs.len();
        self.stubs
            .retain(|stub| now.saturating_sub(stub.opened_at_us) < timeout_us);
        before - self.stubs.len()
    }

    /// Admits a peer from its `Hello`.
    ///
    /// The token verifier runs first, then the admission policy's capacity
    /// check; the peer's stub is freed whether the join is admitted or
    /// rejected (§2.4). A rejection never allocates a session or entity.
    pub fn try_admit(&mut self, hello: &Hello, peer: SocketAddr) -> Result<Admission, Rejection> {
        let now = self.now_us();
        self.sweep_stubs_at(now);
        let result = self.admit_inner(hello, now);
        self.close_stub(peer);
        result
    }

    fn admit_inner(&mut self, hello: &Hello, _now: i64) -> Result<Admission, Rejection> {
        let mode = self.policy.mode();
        let identity = self
            .verifier
            .verify(hello, mode)
            .map_err(|_| Rejection::Auth)?;
        let players = self.active.len();
        self.policy.admit(hello, players)?;

        let session_id = SessionId(self.next_session);
        self.next_session = self.next_session.wrapping_add(1).max(1);
        let player = PlayerId(self.next_player);
        self.next_player = self.next_player.wrapping_add(1).max(1);

        let session = Session {
            id: session_id,
            player,
            entities: Vec::new(),
            token_hash: token_hash(&identity),
            last_seen_tick: Tick(0),
        };
        self.active.insert(session_id, session.clone());
        Ok(Admission { session, identity })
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

    /// Sweeps expired stubs and retained sessions together.
    pub fn sweep(&mut self) -> (usize, usize) {
        (self.sweep_stubs(), self.sweep_retained())
    }

    fn now_us(&self) -> i64 {
        self.clock.monotonic_us().0
    }

    fn take_join_token(&mut self, ip: IpAddr, now: i64) -> Result<(), ConnectionRefusal> {
        let capacity = i64::from(CONNECTIONS_PER_MINUTE_PER_IP) * TOKEN_SCALE;
        let bucket = self.join_buckets.entry(ip).or_insert(JoinBucket {
            tokens: capacity,
            last_refill_us: now,
        });

        let elapsed = now.saturating_sub(bucket.last_refill_us);
        if elapsed > 0 {
            let refill = (i128::from(elapsed)
                * i128::from(CONNECTIONS_PER_MINUTE_PER_IP)
                * i128::from(TOKEN_SCALE)
                / i128::from(US_PER_MINUTE)) as i64;
            bucket.tokens = bucket.tokens.saturating_add(refill).min(capacity);
            bucket.last_refill_us = now;
        }

        if bucket.tokens >= TOKEN_SCALE {
            bucket.tokens -= TOKEN_SCALE;
            Ok(())
        } else {
            let missing = TOKEN_SCALE - bucket.tokens;
            let units_per_minute =
                i128::from(CONNECTIONS_PER_MINUTE_PER_IP) * i128::from(TOKEN_SCALE);
            let retry_after_us = i128::from(missing) * i128::from(US_PER_MINUTE) / units_per_minute;
            Err(ConnectionRefusal::RateLimited {
                retry_after_us: i64::try_from(retry_after_us).unwrap_or(i64::MAX),
            })
        }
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
