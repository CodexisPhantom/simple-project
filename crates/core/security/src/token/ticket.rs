//! The join ticket: 163 bytes that prove an account to one server, once.
//!
//! A server checks it alone, against the keys it embeds, so it keeps accepting
//! players while the services are unreachable (security.md §7.2).

use crate::error::{Error, Result};
use crate::key::{KeyPurpose, KeySet, PUBLIC_KEY_LEN, RegisteredKid};
use crate::redemption::RedemptionCache;
use crate::signature::SigningKey;
use crate::token::{EnvelopeLayout, MAX_CLOCK_SKEW_SECS, Validity};

/// Length of a join ticket in bytes.
pub const JOIN_TICKET_LEN: usize = 163;

const LAYOUT: EnvelopeLayout<JOIN_TICKET_LEN> = EnvelopeLayout::new(3);
const NONCE_AT: usize = 19;
const ACCOUNT_AT: usize = 35;
const SESSION_AT: usize = 51;
const SERVER_KEY_AT: usize = 67;

/// What a join ticket says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TicketClaims {
    /// The services key that signs it.
    pub kid: RegisteredKid,
    /// When it is valid.
    pub validity: Validity,
    /// Random; a server accepts it once.
    pub nonce: u128,
    /// The account that joins.
    pub account: u128,
    /// The session chain the ticket was minted from.
    pub session: u128,
    /// Identity public key of the only server that may accept it.
    pub server_key: [u8; PUBLIC_KEY_LEN],
}

impl TicketClaims {
    /// Writes and signs the ticket.
    pub fn encode(&self, key: &SigningKey) -> [u8; JOIN_TICKET_LEN] {
        let mut bytes = [0; JOIN_TICKET_LEN];
        bytes[NONCE_AT..NONCE_AT + 16].copy_from_slice(&self.nonce.to_le_bytes());
        bytes[ACCOUNT_AT..ACCOUNT_AT + 16].copy_from_slice(&self.account.to_le_bytes());
        bytes[SESSION_AT..SESSION_AT + 16].copy_from_slice(&self.session.to_le_bytes());
        bytes[SERVER_KEY_AT..SERVER_KEY_AT + PUBLIC_KEY_LEN].copy_from_slice(&self.server_key);
        LAYOUT.seal(&mut bytes, self.kid, self.validity, key);
        bytes
    }

    /// Reads a ticket, if `keys` signed it for `own_key` and it is valid at
    /// `now`. Does not spend it: a server admits a player with
    /// [`redeem`](Self::redeem).
    pub fn verify(
        bytes: &[u8],
        keys: &KeySet<RegisteredKid>,
        own_key: &[u8; PUBLIC_KEY_LEN],
        now: u64,
        skew_secs: u64,
    ) -> Result<Self> {
        let ticket = LAYOUT.open(bytes, keys, KeyPurpose::Auth, now, skew_secs)?;
        let claims = Self {
            kid: ticket.kid(),
            validity: ticket.validity(),
            nonce: u128::from_le_bytes(ticket.field(NONCE_AT)),
            account: u128::from_le_bytes(ticket.field(ACCOUNT_AT)),
            session: u128::from_le_bytes(ticket.field(SESSION_AT)),
            server_key: ticket.field(SERVER_KEY_AT),
        };
        if claims.server_key != *own_key {
            return Err(Error::WrongServer);
        }
        Ok(claims)
    }

    /// Verifies a ticket and spends its nonce, so a second presentation is
    /// refused.
    pub fn redeem(
        bytes: &[u8],
        keys: &KeySet<RegisteredKid>,
        own_key: &[u8; PUBLIC_KEY_LEN],
        now: u64,
        skew_secs: u64,
        seen: &mut RedemptionCache,
    ) -> Result<Self> {
        let claims = Self::verify(bytes, keys, own_key, now, skew_secs)?;
        // The nonce is remembered as long as `verify` accepts the ticket, skew
        // included. Until `expires_at` only, it could be replayed after that.
        let accepted_until = claims
            .validity
            .expires_at
            .saturating_add(skew_secs.min(MAX_CLOCK_SKEW_SECS));
        seen.check_and_insert(claims.nonce, accepted_until, now)?;
        Ok(claims)
    }
}
