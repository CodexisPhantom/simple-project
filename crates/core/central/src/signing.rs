//! Services Ed25519 signing keys: the only module that signs bytes.
//!
//! Keys are loaded by their 16-bit `kid` from [`Config`](crate::Config).
//! Rotation and the two purpose-separated key sets land in M8-015; this
//! skeleton loads, signs with and verifies one key per `kid`.

use std::collections::BTreeMap;
use std::fmt;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

use crate::config::{ED25519_KEY_BYTES, SigningKeyEntry};
use crate::{Error, Result};

/// A signature together with the key id that produced it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Signed {
    /// The `kid` of the signing key.
    pub kid: u16,
    /// The 64-byte Ed25519 signature.
    pub signature: [u8; 64],
}

/// The loaded services signing keys indexed by `kid`.
#[derive(Clone)]
pub struct SigningKeys {
    keys: BTreeMap<u16, SigningKey>,
}

impl SigningKeys {
    /// An empty key set (configuration defaults).
    pub fn empty() -> Self {
        Self {
            keys: BTreeMap::new(),
        }
    }

    /// Load every configured key entry; duplicate or malformed entries fail.
    pub fn from_entries(entries: &[SigningKeyEntry]) -> Result<Self> {
        let mut keys = Self::empty();
        for entry in entries {
            keys.insert(entry.kid, entry.secret)?;
        }
        Ok(keys)
    }

    /// Insert one 32-byte Ed25519 secret under `kid`.
    pub fn insert(&mut self, kid: u16, secret: [u8; ED25519_KEY_BYTES]) -> Result<()> {
        if self.keys.contains_key(&kid) {
            return Err(Error::SigningKey {
                kid,
                reason: "duplicate kid".to_owned(),
            });
        }
        self.keys.insert(kid, SigningKey::from_bytes(&secret));
        Ok(())
    }

    /// Sign `payload` with the key for `kid`.
    pub fn sign_with(&self, kid: u16, payload: &[u8]) -> Result<[u8; 64]> {
        let key = self.keys.get(&kid).ok_or(Error::UnknownKeyId(kid))?;
        let signature: Signature = key.sign(payload);
        Ok(signature.to_bytes())
    }

    /// Sign `payload` with the newest key (the largest `kid` in the set).
    pub fn sign(&self, payload: &[u8]) -> Result<Signed> {
        let (&kid, key) = self.keys.iter().next_back().ok_or(Error::NoSigningKey)?;
        let signature: Signature = key.sign(payload);
        Ok(Signed {
            kid,
            signature: signature.to_bytes(),
        })
    }

    /// Verify a 64-byte signature made by `kid` over `payload`.
    pub fn verify(&self, kid: u16, payload: &[u8], signature: &[u8; 64]) -> Result<()> {
        let key = self.keys.get(&kid).ok_or(Error::UnknownKeyId(kid))?;
        let signature = Signature::from_bytes(signature);
        key.verifying_key().verify_strict(payload, &signature)?;
        Ok(())
    }

    /// The 32-byte public key for `kid`, if loaded.
    pub fn public_key(&self, kid: u16) -> Option<[u8; ED25519_KEY_BYTES]> {
        self.keys
            .get(&kid)
            .map(|key| key.verifying_key().to_bytes())
    }

    /// Verify that `public_key` is a valid Ed25519 point, returning it decoded.
    pub fn verifying_key(public_key: [u8; ED25519_KEY_BYTES]) -> Result<VerifyingKey> {
        Ok(VerifyingKey::from_bytes(&public_key)?)
    }

    /// Iterate over the loaded `kid`s in ascending order.
    pub fn kids(&self) -> impl Iterator<Item = u16> + '_ {
        self.keys.keys().copied()
    }

    /// Number of loaded keys.
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// Whether no keys are loaded.
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
}

impl fmt::Debug for SigningKeys {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SigningKeys")
            .field("kids", &self.keys.keys().collect::<Vec<_>>())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::SigningKeys;
    use crate::config::SigningKeyEntry;

    fn entry(kid: u16, seed: u8) -> SigningKeyEntry {
        SigningKeyEntry {
            kid,
            secret: [seed; 32],
        }
    }

    #[test]
    fn sign_and_verify_round_trip() {
        let keys = SigningKeys::from_entries(&[entry(1, 7)]).unwrap();
        let signed = keys.sign(b"sixm-payload").unwrap();
        assert_eq!(signed.kid, 1);
        keys.verify(1, b"sixm-payload", &signed.signature).unwrap();
        assert!(keys.verify(1, b"other", &signed.signature).is_err());
        assert!(keys.verify(2, b"sixm-payload", &signed.signature).is_err());
        assert_eq!(keys.kids().collect::<Vec<_>>(), vec![1]);
        assert_eq!(keys.public_key(1).map(|key| key.len()), Some(32));
        assert!(keys.public_key(2).is_none());
    }

    #[test]
    fn newest_kid_signs_and_unknown_kid_fails() {
        let keys = SigningKeys::from_entries(&[entry(1, 1), entry(4, 4)]).unwrap();
        let signed = keys.sign(b"artifact").unwrap();
        assert_eq!(signed.kid, 4);
        keys.verify(4, b"artifact", &signed.signature).unwrap();
        assert!(keys.sign_with(9, b"artifact").is_err());

        let empty = SigningKeys::empty();
        assert!(empty.is_empty());
        assert!(empty.sign(b"artifact").is_err());

        let error = SigningKeys::from_entries(&[entry(1, 1), entry(1, 2)]).unwrap_err();
        assert!(error.to_string().contains("duplicate kid"), "{error}");
    }

    #[test]
    fn debug_does_not_print_secret_material() {
        let keys = SigningKeys::from_entries(&[entry(2, 0xaa)]).unwrap();
        let debug = format!("{keys:?}");
        assert!(debug.contains("kids"), "{debug}");
        assert!(!debug.contains("aa"), "{debug}");
    }
}
