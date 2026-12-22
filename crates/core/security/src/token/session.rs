//! The session token: 115 bytes that prove an account to the services.
//!
//! Only the launcher holds it; it never reaches a game server or the game
//! process (security.md §7.1).

use crate::error::Result;
use crate::key::{KeyPurpose, KeySet, RegisteredKid};
use crate::signature::SigningKey;
use crate::token::{EnvelopeLayout, Validity};

/// Length of a session token in bytes.
pub const SESSION_TOKEN_LEN: usize = 115;

const LAYOUT: EnvelopeLayout<SESSION_TOKEN_LEN> = EnvelopeLayout::new(3);
const ACCOUNT_AT: usize = 19;
const SESSION_AT: usize = 35;

/// What a session token says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionClaims {
    /// The services key that signs it.
    pub kid: RegisteredKid,
    /// When it is valid.
    pub validity: Validity,
    /// The account.
    pub account: u128,
    /// The chain the refresh token rotates inside.
    pub session: u128,
}

impl SessionClaims {
    /// Writes and signs the token.
    pub fn encode(&self, key: &SigningKey) -> [u8; SESSION_TOKEN_LEN] {
        let mut bytes = [0; SESSION_TOKEN_LEN];
        bytes[ACCOUNT_AT..ACCOUNT_AT + 16].copy_from_slice(&self.account.to_le_bytes());
        bytes[SESSION_AT..SESSION_AT + 16].copy_from_slice(&self.session.to_le_bytes());
        LAYOUT.seal(&mut bytes, self.kid, self.validity, key);
        bytes
    }

    /// Reads a token, if `keys` signed it and it is valid at `now`.
    pub fn verify(
        bytes: &[u8],
        keys: &KeySet<RegisteredKid>,
        now: u64,
        skew_secs: u64,
    ) -> Result<Self> {
        let token = LAYOUT.open(bytes, keys, KeyPurpose::Auth, now, skew_secs)?;
        Ok(Self {
            kid: token.kid(),
            validity: token.validity(),
            account: u128::from_le_bytes(token.field(ACCOUNT_AT)),
            session: u128::from_le_bytes(token.field(SESSION_AT)),
        })
    }
}
