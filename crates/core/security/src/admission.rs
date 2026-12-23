//! Who may join a server that runs, and how many: the settings of its operator and nothing else.
//!
//! `sixm-net` owns the handshake order and asks a [`TokenVerifier`] and an
//! [`AdmissionPolicy`](sixm_net::AdmissionPolicy); a [`Gate`] is both. It checks the tickets of
//! players with an account against the keys of the services, which may change under it, and needs no
//! word from them to let anybody in (ADR-0041).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use bitcode::{Decode, Encode};
use serde::{Deserialize, Serialize};
use sixm_net::{AuthRefusal, DevAuth, Rejection, TokenVerifier, VerifiedIdentity};
use sixm_proto::Hello;
use sixm_telemetry::{Clock, SystemClock};

use crate::ban::{Ban, Bans};
use crate::config::Limits;
use crate::error::Error;
use crate::key::{PUBLIC_KEY_LEN, PublicKeySet};
use crate::redemption::RedemptionCache;
use crate::token::ticket::TicketClaims;

/// Whether players need a SixM account. The operator of a server decides.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Encode, Decode, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Accounts {
    /// Only players with an account may join.
    Required,
    /// Whoever has an account is known by it, and everybody else by the name they give.
    #[default]
    Optional,
    /// Everybody is known by the name they give. Accounts are not looked at.
    Off,
}

impl Accounts {
    /// The word in the config.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Required => "required",
            Self::Optional => "optional",
            Self::Off => "off",
        }
    }
}

/// What tickets are checked with.
struct Tickets {
    keys: PublicKeySet,
    /// The identity key of this server: a ticket for another one is worth nothing here.
    own_key: [u8; PUBLIC_KEY_LEN],
    seen: RedemptionCache,
    skew_secs: u64,
}

/// The admission of a server that runs.
///
/// The clones are one gate. The registry of the sessions has two of them, as its verifier and as its
/// policy, and whoever hears from the services has a third to change the keys.
#[derive(Clone)]
pub struct Gate {
    accounts: Accounts,
    max_players: u16,
    tickets: Arc<Mutex<Tickets>>,
    bans: Option<Bans>,
}

impl Gate {
    /// A gate for `max_players`. A ticket counts if one of `keys` signed it for `own_key`.
    pub fn new(
        accounts: Accounts,
        max_players: u16,
        keys: PublicKeySet,
        own_key: [u8; PUBLIC_KEY_LEN],
    ) -> Self {
        let limits = Limits::default();
        let tickets = Tickets {
            keys,
            own_key,
            seen: RedemptionCache::from_limits(&limits),
            skew_secs: limits.join_ticket_skew_secs,
        };
        Self {
            accounts,
            max_players,
            tickets: Arc::new(Mutex::new(tickets)),
            bans: None,
        }
    }

    /// Keeps out who is on `bans`. The clones made before do not.
    ///
    /// shortcut: only accounts, so a banned player comes back as a guest unless accounts are
    /// required; add local ids when `Hello` carries one.
    #[must_use]
    pub fn with_bans(self, bans: Bans) -> Self {
        Self {
            bans: Some(bans),
            ..self
        }
    }

    /// Checks tickets with `keys` from now on.
    pub fn trust(&self, keys: PublicKeySet) {
        self.tickets().keys = keys;
    }

    /// Whether players need an account.
    pub const fn accounts(&self) -> Accounts {
        self.accounts
    }

    /// Places on the server.
    pub const fn max_players(&self) -> u16 {
        self.max_players
    }

    /// Every change is one assignment, so a panic elsewhere leaves nothing half done.
    fn tickets(&self) -> MutexGuard<'_, Tickets> {
        self.tickets.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn check(&self, hello: &Hello, now: u64) -> Result<VerifiedIdentity, AuthRefusal> {
        match (self.accounts, &hello.ticket) {
            (Accounts::Required | Accounts::Optional, Some(ticket)) => self.redeem(ticket, now),
            (Accounts::Optional, None) | (Accounts::Off, _) => DevAuth.verify(hello),
            (Accounts::Required, None) => Err(AuthRefusal::AccountNeeded),
        }
    }

    fn redeem(&self, ticket: &[u8], now: u64) -> Result<VerifiedIdentity, AuthRefusal> {
        let mut tickets = self.tickets();
        let tickets = &mut *tickets;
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
    fn verify(&self, hello: &Hello) -> Result<VerifiedIdentity, AuthRefusal> {
        self.check(hello, unix_now())
    }
}

impl sixm_net::AdmissionPolicy for Gate {
    fn capacity(&self) -> Option<usize> {
        Some(self.max_players.into())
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
        let limit = self.max_players;
        if players >= usize::from(limit) {
            return Err(Rejection::Capacity { limit });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
