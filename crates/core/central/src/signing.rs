//! Services Ed25519 signing keys: the only module that signs bytes.
//!
//! Keys are loaded by their 16-bit `kid` from [`Config`](crate::Config).
//! The auth and license `kid` ranges are purpose-separated (services.md §3.3):
//! signing chooses the newest loaded key in the requested purpose's range,
//! while verification keeps every active key by `kid`.

use std::collections::BTreeMap;
use std::fmt;

use ed25519_dalek::{Signature, Signer, SigningKey};
use sixm_security::{KeyList, KeyListEntry, KeyPurpose, RegisteredKid};
use zeroize::Zeroizing;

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
            keys.insert(entry.kid, &entry.secret)?;
        }
        Ok(keys)
    }

    /// Insert one 32-byte Ed25519 secret under `kid`; the reserved kid 0 is
    /// refused.
    pub fn insert(&mut self, kid: u16, secret: &[u8; ED25519_KEY_BYTES]) -> Result<()> {
        if RegisteredKid(kid).purpose().is_none() {
            return Err(Error::SigningKey {
                kid,
                reason: "kid 0 is reserved".to_owned(),
            });
        }
        if self.keys.contains_key(&kid) {
            return Err(Error::SigningKey {
                kid,
                reason: "duplicate kid".to_owned(),
            });
        }
        self.keys.insert(kid, SigningKey::from_bytes(secret));
        Ok(())
    }

    /// Sign `payload` with the key for `kid`.
    pub fn sign_with(&self, kid: u16, payload: &[u8]) -> Result<[u8; 64]> {
        let key = self.keys.get(&kid).ok_or(Error::UnknownKeyId(kid))?;
        let signature: Signature = key.sign(payload);
        Ok(signature.to_bytes())
    }

    /// Sign `payload` with the newest key of `purpose` (the largest `kid` in
    /// that purpose's range).
    pub fn sign_for(&self, purpose: KeyPurpose, payload: &[u8]) -> Result<Signed> {
        let (&kid, key) = self
            .keys
            .iter()
            .rev()
            .find(|&(&kid, _)| RegisteredKid(kid).purpose() == Some(purpose))
            .ok_or(Error::NoSigningKey)?;
        let signature: Signature = key.sign(payload);
        Ok(Signed {
            kid,
            signature: signature.to_bytes(),
        })
    }

    /// The newest key of `purpose`, for the credentials that `sixm-security` lays out and signs.
    pub(crate) fn newest(
        &self,
        purpose: KeyPurpose,
    ) -> Result<(RegisteredKid, sixm_security::SigningKey)> {
        let mut newest_first = self.keys.iter().rev();
        newest_first
            .find(|&(&kid, _)| RegisteredKid(kid).purpose() == Some(purpose))
            .map(|(&kid, key)| {
                let seed = Zeroizing::new(key.to_bytes());
                (
                    RegisteredKid(kid),
                    sixm_security::SigningKey::from_seed(&seed),
                )
            })
            .ok_or(Error::NoSigningKey)
    }

    /// Verify a 64-byte signature made by `kid` over `payload`.
    pub fn verify(&self, kid: u16, payload: &[u8], signature: &[u8; 64]) -> Result<()> {
        let key = self.keys.get(&kid).ok_or(Error::UnknownKeyId(kid))?;
        let signature = Signature::from_bytes(signature);
        key.verifying_key()
            .verify_strict(payload, &signature)
            .map_err(|error| Error::Signature(error.to_string()))?;
        Ok(())
    }

    /// The 32-byte public key for `kid`, if loaded.
    pub fn public_key(&self, kid: u16) -> Option<[u8; ED25519_KEY_BYTES]> {
        self.keys
            .get(&kid)
            .map(|key| key.verifying_key().to_bytes())
    }

    /// Iterate over the loaded `kid`s in ascending order.
    pub fn kids(&self) -> impl Iterator<Item = u16> + '_ {
        self.keys.keys().copied()
    }

    /// The active public keys as the shared wire key list, in ascending order.
    pub fn key_list(&self) -> KeyList {
        KeyList::from_entries(
            self.keys
                .iter()
                .map(|(&kid, key)| KeyListEntry {
                    kid,
                    public_key: key.verifying_key().to_bytes(),
                })
                .collect(),
        )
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
    use crate::{AppState, build_router};
    use axum::body::{Body, to_bytes};
    use axum::http::{Method, Request, StatusCode};
    use sixm_security::KeyPurpose;
    use sixm_security::{KeyList, PublicKeySet};
    use sixm_telemetry::clock::VirtualClock;
    use std::sync::Arc;
    use tower::ServiceExt;
    use zeroize::Zeroizing;

    fn entry(kid: u16, seed: u8) -> SigningKeyEntry {
        SigningKeyEntry {
            kid,
            secret: Zeroizing::new([seed; 32]),
        }
    }

    #[test]
    fn sign_and_verify_round_trip() {
        let keys = SigningKeys::from_entries(&[entry(1, 7)]).unwrap();
        let signed = keys.sign_for(KeyPurpose::Auth, b"sixm-payload").unwrap();
        assert_eq!(signed.kid, 1);
        keys.verify(1, b"sixm-payload", &signed.signature).unwrap();
        assert!(keys.verify(1, b"other", &signed.signature).is_err());
        assert!(keys.verify(2, b"sixm-payload", &signed.signature).is_err());
        assert_eq!(keys.kids().collect::<Vec<_>>(), vec![1]);
        assert_eq!(keys.public_key(1).map(|key| key.len()), Some(32));
        assert!(keys.public_key(2).is_none());
    }

    #[test]
    fn newest_kid_per_purpose_signs_and_unknown_kid_fails() {
        let keys = SigningKeys::from_entries(&[
            entry(1, 1),
            entry(4, 4),
            entry(32768, 8),
            entry(32769, 9),
        ])
        .unwrap();
        let signed = keys.sign_for(KeyPurpose::Auth, b"artifact").unwrap();
        assert_eq!(signed.kid, 4);
        keys.verify(4, b"artifact", &signed.signature).unwrap();
        let signed = keys.sign_for(KeyPurpose::License, b"artifact").unwrap();
        assert_eq!(signed.kid, 32769);
        keys.verify(32769, b"artifact", &signed.signature).unwrap();
        assert!(keys.sign_with(9, b"artifact").is_err());

        let empty = SigningKeys::empty();
        assert!(empty.is_empty());
        assert!(empty.sign_for(KeyPurpose::Auth, b"artifact").is_err());
        assert!(empty.sign_for(KeyPurpose::License, b"artifact").is_err());

        let auth_only = SigningKeys::from_entries(&[entry(1, 1)]).unwrap();
        assert!(
            auth_only
                .sign_for(KeyPurpose::License, b"artifact")
                .is_err()
        );

        let error = SigningKeys::from_entries(&[entry(1, 1), entry(1, 2)]).unwrap_err();
        assert!(error.to_string().contains("duplicate kid"), "{error}");

        let mut keys = SigningKeys::empty();
        let error = keys.insert(0, &[0x11; 32]).unwrap_err();
        assert!(error.to_string().contains("kid 0 is reserved"), "{error}");
        assert!(SigningKeys::from_entries(&[entry(0, 1)]).is_err());
    }

    #[test]
    fn debug_does_not_print_secret_material() {
        let keys = SigningKeys::from_entries(&[entry(2, 0xaa)]).unwrap();
        let debug = format!("{keys:?}");
        assert!(debug.contains("kids"), "{debug}");
        assert!(!debug.contains("aa"), "{debug}");
    }

    #[tokio::test]
    async fn signing_keys_matches_embedded() {
        // Deterministic test keys matching the checked-in embedded public keys.
        let mut keys = SigningKeys::empty();
        keys.insert(1, &[0x11; 32]).unwrap();
        keys.insert(32768, &[0x22; 32]).unwrap();
        let pool = sqlx_postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect_lazy("postgres://sixm:sixm@127.0.0.1:1/sixm_services")
            .unwrap();
        let state = AppState::new(pool, keys, Arc::new(VirtualClock::new(0, 0)));
        let response = build_router(state)
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v1/signing-keys")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        let served = KeyList::decode(&body).expect("served key list decodes");
        assert_eq!(served, KeyList::from_set(PublicKeySet::embedded()));
    }
}
