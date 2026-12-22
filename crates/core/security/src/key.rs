//! Verification keys: identifiers, fingerprints and the fail-closed key set.
//!
//! Two identifier schemes live here on purpose (security.md §9). The services'
//! keys are enumerated by a central authority and carry a [`RegisteredKid`];
//! update, publisher and server keys have no registry and carry a [`KeyId`]
//! derived from the key itself. [`KeySet`] is generic over the two, so a key
//! of one kind can never be looked up by the identifier of the other.

use std::collections::BTreeMap;
use std::fmt;

use ed25519_dalek::VerifyingKey;
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::signature::{SIGNATURE_LEN, verify_with};

/// Length of a raw Ed25519 public key in bytes.
pub const PUBLIC_KEY_LEN: usize = 32;

/// DER of an Ed25519 `SubjectPublicKeyInfo` up to the key bytes (RFC 8410 §4).
/// Every field before the key is constant, so no ASN.1 encoder is needed.
const SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

/// The `kid` of a services key, as carried by tokens, tickets and
/// certificates (services.md §3.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RegisteredKid(pub u16);

impl fmt::Display for RegisteredKid {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, formatter)
    }
}

/// The identifier of a self-certifying key: the first 8 bytes of its
/// [`Fingerprint`].
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyId([u8; 8]);

impl KeyId {
    /// Wraps an identifier read from a file or a message.
    pub const fn from_bytes(bytes: [u8; 8]) -> Self {
        Self(bytes)
    }

    /// The identifier bytes.
    pub const fn as_bytes(&self) -> &[u8; 8] {
        &self.0
    }
}

impl fmt::Display for KeyId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_hex(formatter, &self.0)
    }
}

impl fmt::Debug for KeyId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "KeyId({self})")
    }
}

/// SHA-256 of a key's DER `SubjectPublicKeyInfo`, the value certificate
/// pinning compares and the server console prints (security.md §7.3).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    /// Wraps a fingerprint read from a file or a message.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// The fingerprint bytes.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_hex(formatter, &self.0)
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Fingerprint({self})")
    }
}

/// An Ed25519 public key that decoded to a valid, non-weak curve point.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PublicKey(VerifyingKey);

impl PublicKey {
    /// Decodes a raw key. Bytes that are not a curve point, and small-order
    /// points under which one signature fits many messages, are refused.
    pub fn from_bytes(bytes: &[u8; PUBLIC_KEY_LEN]) -> Result<Self> {
        match VerifyingKey::from_bytes(bytes) {
            Ok(key) if !key.is_weak() => Ok(Self(key)),
            _ => Err(Error::InvalidPublicKey),
        }
    }

    /// The raw key bytes.
    pub fn as_bytes(&self) -> &[u8; PUBLIC_KEY_LEN] {
        self.0.as_bytes()
    }

    /// SHA-256 over the key's `SubjectPublicKeyInfo`.
    pub fn fingerprint(&self) -> Fingerprint {
        let mut hasher = Sha256::new();
        hasher.update(SPKI_PREFIX);
        hasher.update(self.as_bytes());
        Fingerprint(hasher.finalize().into())
    }

    /// The self-certifying identifier: the first 8 bytes of
    /// [`fingerprint`](Self::fingerprint).
    pub fn key_id(&self) -> KeyId {
        let fingerprint = self.fingerprint();
        let mut id = [0; 8];
        id.copy_from_slice(&fingerprint.0[..8]);
        KeyId(id)
    }

    pub(crate) fn from_verifying(key: VerifyingKey) -> Self {
        Self(key)
    }

    pub(crate) fn verifying(&self) -> &VerifyingKey {
        &self.0
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PublicKey(")?;
        write_hex(formatter, self.as_bytes())?;
        formatter.write_str(")")
    }
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::RegisteredKid {}
    impl Sealed for super::KeyId {}
}

/// An identifier a [`KeySet`] can be addressed by: [`RegisteredKid`] or
/// [`KeyId`].
pub trait KeyAddress: Copy + Ord + sealed::Sealed {
    /// The refusal for an identifier the set does not hold.
    fn unknown(self) -> Error;
}

impl KeyAddress for RegisteredKid {
    fn unknown(self) -> Error {
        Error::UnknownKid(self)
    }
}

impl KeyAddress for KeyId {
    fn unknown(self) -> Error {
        Error::UnknownKeyId(self)
    }
}

/// The public keys a verifier trusts, addressed by identifier.
///
/// Every lookup fails closed: an identifier that is not in the set is refused,
/// with no fallback to another key. Rotation is therefore a data change: insert
/// the new key, and [`remove`](Self::remove) the old one after its overlap.
#[derive(Debug, Clone)]
pub struct KeySet<Id: KeyAddress> {
    keys: BTreeMap<Id, PublicKey>,
}

impl<Id: KeyAddress> KeySet<Id> {
    /// An empty set, which refuses every signature.
    pub const fn new() -> Self {
        Self {
            keys: BTreeMap::new(),
        }
    }

    /// The key addressed by `id`, or the identifier's own unknown-key error.
    pub fn get(&self, id: Id) -> Result<&PublicKey> {
        self.keys.get(&id).ok_or_else(|| id.unknown())
    }

    /// Verifies `signature` over `message` with the key addressed by `id` and
    /// returns that key.
    pub fn verify(
        &self,
        id: Id,
        message: &[u8],
        signature: &[u8; SIGNATURE_LEN],
    ) -> Result<&PublicKey> {
        let key = self.get(id)?;
        verify_with(key, message, signature)?;
        Ok(key)
    }

    /// Stops trusting the key addressed by `id` and returns it.
    pub fn remove(&mut self, id: Id) -> Option<PublicKey> {
        self.keys.remove(&id)
    }

    /// Number of trusted keys.
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// Whether the set trusts no key.
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
}

impl KeySet<RegisteredKid> {
    /// Trusts `key` under `kid`. Inserting the same key again is a no-op; a
    /// different key under a taken `kid` is refused, so a refreshed key list
    /// cannot silently replace a trusted key.
    pub fn insert(&mut self, kid: RegisteredKid, key: PublicKey) -> Result<()> {
        match self.keys.get(&kid) {
            Some(existing) if *existing != key => Err(Error::DuplicateKid(kid)),
            Some(_) => Ok(()),
            None => {
                self.keys.insert(kid, key);
                Ok(())
            }
        }
    }
}

impl KeySet<KeyId> {
    /// Trusts `key` under the identifier derived from it, which is returned.
    pub fn insert_self_certifying(&mut self, key: PublicKey) -> KeyId {
        let id = key.key_id();
        self.keys.insert(id, key);
        id
    }
}

impl<Id: KeyAddress> Default for KeySet<Id> {
    fn default() -> Self {
        Self::new()
    }
}

fn write_hex(formatter: &mut fmt::Formatter<'_>, bytes: &[u8]) -> fmt::Result {
    bytes
        .iter()
        .try_for_each(|byte| write!(formatter, "{byte:02x}"))
}

#[cfg(test)]
mod tests {
    use super::{KeyId, KeySet, PublicKey, RegisteredKid};
    use crate::error::Error;
    use crate::signature::SigningKey;

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_seed(&[seed; 32])
    }

    #[test]
    fn either_key_of_a_set_verifies_and_is_named() {
        let (old, new) = (key(1), key(2));
        let mut keys = KeySet::new();
        keys.insert(RegisteredKid(1), old.public_key()).unwrap();
        keys.insert(RegisteredKid(2), new.public_key()).unwrap();
        assert_eq!(keys.len(), 2);

        let verified = keys.verify(RegisteredKid(1), b"m", &old.sign(b"m"));
        assert_eq!(verified, Ok(&old.public_key()));
        let verified = keys.verify(RegisteredKid(2), b"m", &new.sign(b"m"));
        assert_eq!(verified, Ok(&new.public_key()));

        // The addressed key is the only one tried.
        let crossed = keys.verify(RegisteredKid(2), b"m", &old.sign(b"m"));
        assert_eq!(crossed, Err(Error::InvalidSignature));
    }

    #[test]
    fn removed_key_stops_verifying_on_the_next_call() {
        let signer = key(1);
        let signature = signer.sign(b"m");
        let mut keys = KeySet::new();
        keys.insert(RegisteredKid(1), signer.public_key()).unwrap();
        keys.verify(RegisteredKid(1), b"m", &signature).unwrap();

        assert_eq!(keys.remove(RegisteredKid(1)), Some(signer.public_key()));
        assert!(keys.is_empty());
        assert_eq!(
            keys.verify(RegisteredKid(1), b"m", &signature),
            Err(Error::UnknownKid(RegisteredKid(1)))
        );
    }

    #[test]
    fn unknown_identifiers_fail_closed_with_their_own_error() {
        let signer = key(1);
        let signature = signer.sign(b"m");

        let mut registered = KeySet::new();
        registered
            .insert(RegisteredKid(1), signer.public_key())
            .unwrap();
        assert_eq!(
            registered.verify(RegisteredKid(9), b"m", &signature),
            Err(Error::UnknownKid(RegisteredKid(9)))
        );

        let mut anchors = KeySet::<KeyId>::new();
        let id = anchors.insert_self_certifying(signer.public_key());
        anchors.verify(id, b"m", &signature).unwrap();
        let unknown = key(2).public_key().key_id();
        assert_eq!(
            anchors.verify(unknown, b"m", &signature),
            Err(Error::UnknownKeyId(unknown))
        );
    }

    #[test]
    fn taken_kid_is_never_replaced() {
        let mut keys = KeySet::new();
        keys.insert(RegisteredKid(1), key(1).public_key()).unwrap();
        keys.insert(RegisteredKid(1), key(1).public_key()).unwrap();
        assert_eq!(
            keys.insert(RegisteredKid(1), key(2).public_key()),
            Err(Error::DuplicateKid(RegisteredKid(1)))
        );
        assert_eq!(keys.get(RegisteredKid(1)), Ok(&key(1).public_key()));
    }

    #[test]
    fn undecodable_and_weak_keys_are_refused() {
        // y = 2 is not on the curve; y = 1 is the identity, a small-order point.
        for y in [2, 1] {
            let mut bytes = [0; 32];
            bytes[0] = y;
            assert_eq!(PublicKey::from_bytes(&bytes), Err(Error::InvalidPublicKey));
        }
    }
}
