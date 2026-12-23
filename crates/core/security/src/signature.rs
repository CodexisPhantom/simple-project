//! Ed25519 signing and verification over a byte slice.
//!
//! The signature covers exactly the bytes the caller passes. There is no
//! domain-separation prefix: every signed structure starts with its own
//! version byte, and artifact kinds differ in signed length and in the key set
//! that verifies them (security.md §2 of the implementation plan).

use ed25519_dalek::{Signature, Signer};
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::key::{PUBLIC_KEY_LEN, PublicKey};

/// Length of an Ed25519 signature in bytes.
pub const SIGNATURE_LEN: usize = 64;

/// An Ed25519 private key. The secret is wiped on drop and never printed.
#[derive(Debug, Clone)]
pub struct SigningKey(ed25519_dalek::SigningKey);

impl SigningKey {
    /// Builds the key from its 32-byte secret seed.
    pub fn from_seed(seed: &[u8; 32]) -> Self {
        Self(ed25519_dalek::SigningKey::from_bytes(seed))
    }

    /// The secret seed, for the one file that keeps it.
    pub(crate) fn seed(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(self.0.to_bytes())
    }

    /// The matching public key.
    pub fn public_key(&self) -> PublicKey {
        PublicKey::from_verifying(self.0.verifying_key())
    }

    /// Signs exactly `message`.
    pub fn sign(&self, message: &[u8]) -> [u8; SIGNATURE_LEN] {
        self.0.sign(message).to_bytes()
    }
}

/// Verifies `signature` over exactly `message` with a raw public key.
///
/// A key that does not decode is an [`Error::InvalidSignature`] like any other
/// mismatch: to the caller both mean that nothing vouches for `message`.
pub fn verify_detached(
    key: &[u8; PUBLIC_KEY_LEN],
    message: &[u8],
    signature: &[u8; SIGNATURE_LEN],
) -> Result<()> {
    let key = PublicKey::from_bytes(key).map_err(|_| Error::InvalidSignature)?;
    verify_with(&key, message, signature)
}

pub(crate) fn verify_with(
    key: &PublicKey,
    message: &[u8],
    signature: &[u8; SIGNATURE_LEN],
) -> Result<()> {
    // `verify_strict` also refuses small-order `R`, so a signature has one
    // valid encoding on every verifier.
    key.verifying()
        .verify_strict(message, &Signature::from_bytes(signature))
        .map_err(|_| Error::InvalidSignature)
}

#[cfg(test)]
mod tests {
    use super::SigningKey;

    #[test]
    fn debug_does_not_print_the_secret() {
        let debug = format!("{:?}", SigningKey::from_seed(&[0xab; 32]));
        assert!(!debug.contains("171, 171"), "{debug}");
        assert!(!debug.to_lowercase().contains("abab"), "{debug}");
    }
}
