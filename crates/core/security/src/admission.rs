//! Admission policy: the three modes, the 8-player cap and the refusal reason.
//!
//! `sixm-net` owns the handshake order and calls an [`AdmissionPolicy`] via its
//! own trait of the same name; this module implements that trait. The
//! developer-mode cap is data (the `[net] max_players` setting, default 8),
//! while a licensed server's limit comes from the license certificate's
//! `max_players` field and never from server config (D9, ADR-0009). A [`Gate`] holds the policy of a
//! server that runs, with what it needs to check tickets, and lets both change under it.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use sixm_net::{AuthRefusal, DevAuth, Rejection, TokenVerifier, VerifiedIdentity};
use sixm_proto::Hello;
use sixm_telemetry::{Clock, SystemClock};

pub use sixm_net::auth::AdmissionMode;

use crate::ban::{Ban, Bans};
use crate::config::Limits;
use crate::error::Error;
use crate::key::{PUBLIC_KEY_LEN, PublicKeySet};
use crate::redemption::RedemptionCache;
use crate::token::ticket::TicketClaims;

/// Default developer-mode player cap (D9, ADR-0009).
pub const DEFAULT_MAX_PLAYERS: u16 = 8;

/// Number of admitted sessions; retained sessions after a disconnect do not
/// count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct PlayerCount(usize);

impl PlayerCount {
    /// Wraps a session count.
    pub const fn new(count: usize) -> Self {
        Self(count)
    }

    /// The count as a plain `usize`.
    pub const fn get(self) -> usize {
        self.0
    }
}

impl From<usize> for PlayerCount {
    fn from(count: usize) -> Self {
        Self(count)
    }
}

impl From<PlayerCount> for usize {
    fn from(count: PlayerCount) -> Self {
        count.0
    }
}

/// The admission-facing view of a license certificate.
///
/// The signed certificate is [`LicenseClaims`](crate::LicenseClaims); admission
/// only reads `max_players`, with `0` meaning uncapped (services.md §3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LicenseCertificate {
    /// License player cap; `0` means uncapped.
    pub max_players: u32,
}

impl LicenseCertificate {
    /// Builds the admission view of a certificate.
    pub const fn new(max_players: u32) -> Self {
        Self { max_players }
    }
}

/// Why the policy refused a join.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdmissionRefusal {
    /// The server is full at `limit` players.
    Capacity {
        /// Effective player capacity that refused the join.
        limit: u16,
    },
    /// Credential missing or not accepted in the active mode.
    Auth,
}

impl AdmissionRefusal {
    /// Maps the refusal to the transport-level rejection.
    pub const fn rejection(self) -> Rejection {
        match self {
            Self::Capacity { limit } => Rejection::Capacity { limit },
            Self::Auth => Rejection::Auth,
        }
    }
}

/// Effective admission policy built from config and, when licensed, a
/// certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdmissionPolicy {
    mode: AdmissionMode,
    max_players: u16,
    certificate: Option<LicenseCertificate>,
}

impl AdmissionPolicy {
    /// Builds a policy for `mode` with the developer-mode `max_players` cap.
    ///
    /// Licensed mode without a certificate fails closed (capacity `0`) until
    /// [`with_certificate`](Self::with_certificate) supplies one.
    pub const fn new(mode: AdmissionMode, max_players: u16) -> Self {
        Self {
            mode,
            max_players,
            certificate: None,
        }
    }

    /// Attaches a license certificate to a licensed policy.
    pub const fn with_certificate(mut self, certificate: LicenseCertificate) -> Self {
        self.certificate = Some(certificate);
        self
    }

    /// Builds a developer-mode policy with the configured player cap.
    pub const fn developer(max_players: u16) -> Self {
        Self::new(AdmissionMode::Developer, max_players)
    }

    /// Builds an offline/LAN policy with the configured player cap.
    pub const fn offline(max_players: u16) -> Self {
        Self::new(AdmissionMode::Offline, max_players)
    }

    /// Builds a licensed policy whose limit comes from `certificate`.
    pub const fn licensed(certificate: LicenseCertificate) -> Self {
        Self::new(AdmissionMode::Licensed, 0).with_certificate(certificate)
    }

    /// The active mode.
    pub const fn mode(&self) -> AdmissionMode {
        self.mode
    }

    /// Effective capacity; `None` means uncapped (`max_players == 0` on a
    /// license).
    ///
    /// Developer and offline modes use config's `max_players`, with `0`
    /// falling back to the documented default of 8. Licensed mode uses the
    /// certificate's `max_players` and ignores server config.
    pub fn capacity(&self) -> Option<u32> {
        match self.mode {
            AdmissionMode::Licensed => match self.certificate {
                Some(certificate) if certificate.max_players == 0 => None,
                Some(certificate) => Some(certificate.max_players),
                // Fail closed: a licensed policy without a certificate admits nobody.
                None => Some(0),
            },
            AdmissionMode::Developer | AdmissionMode::Offline => {
                let configured = if self.max_players == 0 {
                    DEFAULT_MAX_PLAYERS
                } else {
                    self.max_players
                };
                Some(u32::from(configured))
            }
        }
    }

    /// Checks whether one more player fits under the effective capacity.
    pub fn check(&self, players: PlayerCount) -> Result<(), AdmissionRefusal> {
        if let Some(limit) = self.capacity()
            && players.get() >= limit as usize
        {
            return Err(AdmissionRefusal::Capacity {
                limit: u16::try_from(limit).unwrap_or(u16::MAX),
            });
        }
        Ok(())
    }
}

impl sixm_net::AdmissionPolicy for AdmissionPolicy {
    fn mode(&self) -> AdmissionMode {
        Self::mode(self)
    }

    fn capacity(&self) -> Option<usize> {
        Self::capacity(self).map(|limit| usize::try_from(limit).unwrap_or(usize::MAX))
    }

    fn admit(&self, _: &VerifiedIdentity, players: usize) -> Result<(), Rejection> {
        self.check(PlayerCount::new(players))
            .map_err(AdmissionRefusal::rejection)
    }
}

/// What a licensed server checks tickets with.
struct Tickets {
    keys: PublicKeySet,
    /// The identity key of this server: a ticket for another one is worth nothing here.
    own_key: [u8; PUBLIC_KEY_LEN],
    seen: RedemptionCache,
    skew_secs: u64,
}

struct GateState {
    policy: AdmissionPolicy,
    tickets: Option<Tickets>,
}

/// The admission of a server that runs: who may join, and how many.
///
/// The clones are one gate. The registry of the sessions has two of them, as its verifier and as its
/// policy, and whoever hears from the services has a third to change the keys or to
/// [`end_license`](Self::end_license).
#[derive(Clone)]
pub struct Gate {
    state: Arc<Mutex<GateState>>,
    dev: DevAuth,
    bans: Option<Bans>,
}

impl Gate {
    /// A gate for a server without a license: names, and no tickets.
    pub fn without_license(policy: AdmissionPolicy, dev: DevAuth) -> Self {
        let tickets = None;
        Self {
            state: Arc::new(Mutex::new(GateState { policy, tickets })),
            dev,
            bans: None,
        }
    }

    /// Keeps out who is on `bans`. The clones made before do not.
    ///
    /// shortcut: only accounts, so nobody is kept out in developer mode; add local ids when `Hello`
    /// carries one.
    #[must_use]
    pub fn with_bans(self, bans: Bans) -> Self {
        Self {
            bans: Some(bans),
            ..self
        }
    }

    /// A gate for a licensed server: only tickets for `own_key` that one of `keys` signed.
    pub fn licensed(
        certificate: LicenseCertificate,
        keys: PublicKeySet,
        own_key: [u8; PUBLIC_KEY_LEN],
        dev: DevAuth,
    ) -> Self {
        let limits = Limits::default();
        let gate = Self::without_license(AdmissionPolicy::licensed(certificate), dev);
        gate.state().tickets = Some(Tickets {
            keys,
            own_key,
            seen: RedemptionCache::from_limits(&limits),
            skew_secs: limits.join_ticket_skew_secs,
        });
        gate
    }

    /// Checks tickets with `keys` from now on.
    pub fn trust(&self, keys: PublicKeySet) {
        if let Some(tickets) = &mut self.state().tickets {
            tickets.keys = keys;
        }
    }

    /// Goes on in developer mode with `max_players`. Who is on the server stays, and nobody new gets
    /// in while there are that many.
    pub fn end_license(&self, max_players: u16) {
        *self.state() = GateState {
            policy: AdmissionPolicy::developer(max_players),
            tickets: None,
        };
    }

    /// The policy as it is now.
    pub fn policy(&self) -> AdmissionPolicy {
        self.state().policy
    }

    /// Every change is one assignment, so a panic elsewhere leaves nothing half done.
    fn state(&self) -> MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn redeem(&self, hello: &Hello, now: u64) -> Result<VerifiedIdentity, AuthRefusal> {
        let mut state = self.state();
        let Some(tickets) = &mut state.tickets else {
            return Err(AuthRefusal::UnverifiedTicket);
        };
        let ticket = hello.ticket.as_ref().ok_or(match hello.dev_name {
            Some(_) => AuthRefusal::DeveloperNameNotAllowed,
            None => AuthRefusal::MissingCredentials,
        })?;
        let claims = TicketClaims::redeem(
            ticket,
            &tickets.keys,
            &tickets.own_key,
            now,
            tickets.skew_secs,
            &mut tickets.seen,
        );
        let claims = claims.map_err(|error| match error {
            Error::Replay(_) => AuthRefusal::ReplayedTicket,
            Error::Expired { .. } | Error::NotYetValid { .. } => AuthRefusal::ExpiredTicket,
            Error::WrongServer => AuthRefusal::TicketForAnotherServer,
            _ => AuthRefusal::BadTicket,
        })?;
        Ok(VerifiedIdentity {
            name: None,
            account: Some(claims.account),
        })
    }
}

fn unix_now() -> u64 {
    (SystemClock.unix_ms() / 1000)
        .try_into()
        .unwrap_or_default()
}

impl TokenVerifier for Gate {
    fn verify(&self, hello: &Hello, mode: AdmissionMode) -> Result<VerifiedIdentity, AuthRefusal> {
        if mode != AdmissionMode::Licensed {
            return self.dev.verify(hello, mode);
        }
        self.redeem(hello, unix_now())
    }
}

impl sixm_net::AdmissionPolicy for Gate {
    fn mode(&self) -> AdmissionMode {
        self.policy().mode()
    }

    fn capacity(&self) -> Option<usize> {
        sixm_net::AdmissionPolicy::capacity(&self.policy())
    }

    /// A banned player hears that, and not that the server is full.
    fn admit(&self, identity: &VerifiedIdentity, players: usize) -> Result<(), Rejection> {
        if let (Some(bans), Some(account)) = (&self.bans, identity.account)
            && let Some(ban) = bans.refuse(account, unix_now())
        {
            let Ban {
                reason, expires_at, ..
            } = ban;
            return Err(Rejection::Banned { reason, expires_at });
        }
        sixm_net::AdmissionPolicy::admit(&self.policy(), identity, players)
    }
}

#[cfg(test)]
mod tests;
