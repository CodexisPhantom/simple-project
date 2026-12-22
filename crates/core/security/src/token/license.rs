//! The license certificate: 135 bytes that lift the developer-mode player cap
//! of one server (services.md §3.1, §5).

use crate::admission::LicenseCertificate;
use crate::error::{Error, Result};
use crate::key::{KeyPurpose, KeySet, PUBLIC_KEY_LEN, RegisteredKid};
use crate::signature::SigningKey;
use crate::token::{EnvelopeLayout, MAX_CLOCK_SKEW_SECS, Validity};

/// Length of a license certificate in bytes.
pub const LICENSE_CERTIFICATE_LEN: usize = 135;

const LAYOUT: EnvelopeLayout<LICENSE_CERTIFICATE_LEN> = EnvelopeLayout::new(51);
const LICENSE_AT: usize = 3;
const SERVER_KEY_AT: usize = 19;
const MAX_PLAYERS_AT: usize = 67;

/// What a license certificate says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LicenseClaims {
    /// The services key that signs it, from the license set.
    pub kid: RegisteredKid,
    /// When it is valid.
    pub validity: Validity,
    /// The license.
    pub license: u128,
    /// Identity public key of the licensed server.
    pub server_key: [u8; PUBLIC_KEY_LEN],
    /// Player cap; `0` means uncapped.
    pub max_players: u32,
}

impl LicenseClaims {
    /// Writes and signs the certificate.
    pub fn encode(&self, key: &SigningKey) -> [u8; LICENSE_CERTIFICATE_LEN] {
        let mut bytes = [0; LICENSE_CERTIFICATE_LEN];
        bytes[LICENSE_AT..LICENSE_AT + 16].copy_from_slice(&self.license.to_le_bytes());
        bytes[SERVER_KEY_AT..SERVER_KEY_AT + PUBLIC_KEY_LEN].copy_from_slice(&self.server_key);
        bytes[MAX_PLAYERS_AT..MAX_PLAYERS_AT + 4].copy_from_slice(&self.max_players.to_le_bytes());
        LAYOUT.seal(&mut bytes, self.kid, self.validity, key);
        bytes
    }

    /// Reads a certificate, if `keys` signed it for `server_key` and it is
    /// valid at `now`.
    pub fn verify(
        bytes: &[u8],
        keys: &KeySet<RegisteredKid>,
        server_key: &[u8; PUBLIC_KEY_LEN],
        now: u64,
    ) -> Result<Self> {
        let certificate =
            LAYOUT.open(bytes, keys, KeyPurpose::License, now, MAX_CLOCK_SKEW_SECS)?;
        let claims = Self {
            kid: certificate.kid(),
            validity: certificate.validity(),
            license: u128::from_le_bytes(certificate.field(LICENSE_AT)),
            server_key: certificate.field(SERVER_KEY_AT),
            max_players: u32::from_le_bytes(certificate.field(MAX_PLAYERS_AT)),
        };
        if claims.server_key != *server_key {
            return Err(Error::WrongServer);
        }
        Ok(claims)
    }
}

impl From<LicenseClaims> for LicenseCertificate {
    fn from(claims: LicenseClaims) -> Self {
        Self::new(claims.max_players)
    }
}
