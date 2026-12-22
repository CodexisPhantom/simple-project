//! Verification keys: identifiers, fingerprints and the fail-closed key set.
//!
//! Two identifier schemes live here on purpose (security.md §9). The services'
//! keys are enumerated by a central authority and carry a [`RegisteredKid`];
//! update, publisher and server keys have no registry and carry a [`KeyId`]
//! derived from the key itself. [`KeySet`] is generic over the two, so a key
//! of one kind can never be looked up by the identifier of the other.
//!
//! The services' key allocation is split into two purpose-separated ranges
//! (services.md §3.3): auth keys sign session tokens and join tickets, and
//! license keys sign license certificates. [`PublicKeySet::embedded`] carries
//! the current public keys of both ranges, and [`RETIRED_KEY_OVERLAP_SECS`]
//! is the one grace-period constant the rotation runbook reads.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::OnceLock;

use bitcode::{Decode, Encode};
use ed25519_dalek::VerifyingKey;
use sixm_net::Fingerprint;

use crate::error::{Error, Result};
use crate::signature::{SIGNATURE_LEN, verify_with};

/// Length of a raw Ed25519 public key in bytes.
pub const PUBLIC_KEY_LEN: usize = 32;

/// First `kid` allocated to the auth key set (services.md §3.3).
pub const AUTH_KID_MIN: u16 = 1;
/// First `kid` allocated to the license key set (services.md §3.3).
pub const LICENSE_KID_MIN: u16 = 32768;

/// Longest lifetime of an auth artifact: the session access token (15 min).
pub const AUTH_ARTIFACT_LIFETIME_SECS: u64 = 15 * 60;
/// Longest lifetime of a license artifact: the license certificate (1 year).
pub const LICENSE_ARTIFACT_LIFETIME_SECS: u64 = 365 * 24 * 60 * 60;
/// Grace period a retired services key keeps verifying after the longest
/// artifact it signed has expired or been re-signed (1 day = 86,400 s,
/// services.md §3.3).
pub const RETIRED_KEY_OVERLAP_SECS: u64 = 86_400;

/// The purpose a services key is allocated for (services.md §3.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeyPurpose {
    /// Signs session tokens (15 min) and join tickets (60 s).
    Auth,
    /// Signs license certificates (1 year).
    License,
}

impl KeyPurpose {
    /// The first `kid` allocated to this purpose's set.
    pub const fn first_kid(self) -> u16 {
        match self {
            Self::Auth => AUTH_KID_MIN,
            Self::License => LICENSE_KID_MIN,
        }
    }
}

/// When an auth `kid` may be retired: its last issuance plus the longest
/// auth artifact lifetime plus the shared retired-key grace period.
pub const fn auth_retired_at(last_issuance: u64) -> u64 {
    last_issuance
        .saturating_add(AUTH_ARTIFACT_LIFETIME_SECS)
        .saturating_add(RETIRED_KEY_OVERLAP_SECS)
}

/// When a license `kid` may be retired: once every certificate it signed has
/// expired or been re-signed, plus the shared retired-key grace period.
pub const fn license_retired_at(last_certificate_expiry_or_resign: u64) -> u64 {
    last_certificate_expiry_or_resign.saturating_add(RETIRED_KEY_OVERLAP_SECS)
}

/// DER of an Ed25519 `SubjectPublicKeyInfo` up to the key bytes (RFC 8410 §4).
/// Every field before the key is constant, so no ASN.1 encoder is needed.
const SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

/// The `kid` of a services key, as carried by tokens, tickets and
/// certificates (services.md §3.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RegisteredKid(pub u16);

impl RegisteredKid {
    /// The purpose set this `kid` belongs to, or `None` for the reserved 0.
    pub const fn purpose(self) -> Option<KeyPurpose> {
        if self.0 < AUTH_KID_MIN {
            None
        } else if self.0 < LICENSE_KID_MIN {
            Some(KeyPurpose::Auth)
        } else {
            Some(KeyPurpose::License)
        }
    }
}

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
        let mut spki = [0; SPKI_PREFIX.len() + PUBLIC_KEY_LEN];
        spki[..SPKI_PREFIX.len()].copy_from_slice(&SPKI_PREFIX);
        spki[SPKI_PREFIX.len()..].copy_from_slice(self.as_bytes());
        Fingerprint::of_spki(&spki)
    }

    /// The self-certifying identifier: the first 8 bytes of
    /// [`fingerprint`](Self::fingerprint).
    pub fn key_id(&self) -> KeyId {
        let fingerprint = self.fingerprint();
        let mut id = [0; 8];
        id.copy_from_slice(&fingerprint.as_bytes()[..8]);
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

/// The services' registered key set: auth and license public keys by `kid`.
pub type PublicKeySet = KeySet<RegisteredKid>;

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

    /// Iterate over `(id, key)` pairs in ascending identifier order.
    pub fn iter(&self) -> impl Iterator<Item = (Id, &PublicKey)> + '_ {
        self.keys.iter().map(|(&id, key)| (id, key))
    }

    /// Iterate over the trusted identifiers in ascending order.
    pub fn ids(&self) -> impl Iterator<Item = Id> + '_ {
        self.keys.keys().copied()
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
    /// Verifies `signature` with `kid`, requiring it to belong to `purpose`.
    ///
    /// An unknown `kid` reports [`Error::UnknownKid`]; a known `kid` from the
    /// other purpose range fails closed with [`Error::WrongKeyPurpose`].
    pub fn verify_for(
        &self,
        purpose: KeyPurpose,
        kid: RegisteredKid,
        message: &[u8],
        signature: &[u8; SIGNATURE_LEN],
    ) -> Result<&PublicKey> {
        let key = self.get(kid)?;
        if kid.purpose() != Some(purpose) {
            return Err(Error::WrongKeyPurpose {
                kid,
                expected: purpose,
            });
        }
        verify_with(key, message, signature)?;
        Ok(key)
    }

    /// The public keys embedded in this release for both services sets.
    ///
    /// The fixture is checked in under `tests/fixtures/embedded_keys.toml`;
    /// `embedded_matches_checked_in_fixture` pins the two against each other.
    /// A rotation ships a new release with the new public key added and the
    /// retired key removed once its [`RETIRED_KEY_OVERLAP_SECS`] window ends.
    pub fn embedded() -> &'static Self {
        static EMBEDDED: OnceLock<PublicKeySet> = OnceLock::new();
        EMBEDDED.get_or_init(|| {
            let mut set = PublicKeySet::new();
            for &(kid, bytes) in EMBEDDED_KEYS {
                let key = PublicKey::from_bytes(&bytes)
                    .expect("embedded public key fixture must be a valid curve point");
                set.insert(RegisteredKid(kid), key)
                    .expect("embedded key ids must be unique");
            }
            set
        })
    }

    /// Trusts `key` under `kid`. Inserting the same key again is a no-op; a
    /// different key under a taken `kid` is refused, so a refreshed key list
    /// cannot silently replace a trusted key. The reserved kid 0 is refused.
    pub fn insert(&mut self, kid: RegisteredKid, key: PublicKey) -> Result<()> {
        if kid.purpose().is_none() {
            return Err(Error::InvalidKid(kid));
        }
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

/// One `kid` → public key entry of the services key list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub struct KeyListEntry {
    /// The registered key id.
    pub kid: u16,
    /// The raw 32-byte Ed25519 public key.
    pub public_key: [u8; PUBLIC_KEY_LEN],
}

/// The services' current public keys, ordered by `kid` (services.md §3.3).
///
/// This is the one key-list type shared by `GET /v1/signing-keys` and the
/// heartbeat ack's `signing_keys` field, so the two encodings cannot drift.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct KeyList {
    entries: Vec<KeyListEntry>,
}

impl KeyList {
    /// Builds the list from a set, in ascending `kid` order.
    pub fn from_set(keys: &PublicKeySet) -> Self {
        let entries = keys
            .iter()
            .map(|(kid, key)| KeyListEntry {
                kid: kid.0,
                public_key: *key.as_bytes(),
            })
            .collect();
        Self { entries }
    }

    /// Builds a list from already-collected entries, sorted by `kid`.
    pub fn from_entries(mut entries: Vec<KeyListEntry>) -> Self {
        entries.sort_by_key(|entry| entry.kid);
        Self { entries }
    }

    /// The entries in ascending `kid` order.
    pub fn entries(&self) -> &[KeyListEntry] {
        &self.entries
    }

    /// Encodes the list for the wire (`bitcode`, identical for both endpoints).
    pub fn encode(&self) -> Vec<u8> {
        bitcode::encode(self)
    }

    /// Decodes a wire key list, requiring entries in strictly ascending `kid`
    /// order with no duplicates.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let list: Self =
            bitcode::decode(bytes).map_err(|error| Error::InvalidKeyList(error.to_string()))?;
        if !strictly_ascending(&list.entries) {
            return Err(Error::InvalidKeyList(
                "entries must be in strictly ascending kid order".to_owned(),
            ));
        }
        Ok(list)
    }

    /// Validates every entry and builds a verifier key set from the list.
    pub fn key_set(&self) -> Result<PublicKeySet> {
        if !strictly_ascending(&self.entries) {
            return Err(Error::InvalidKeyList(
                "entries must be in strictly ascending kid order".to_owned(),
            ));
        }
        let mut keys = PublicKeySet::new();
        for entry in &self.entries {
            let kid = RegisteredKid(entry.kid);
            if kid.purpose().is_none() {
                return Err(Error::InvalidKeyList(format!(
                    "kid {} is outside the auth and license ranges",
                    entry.kid
                )));
            }
            keys.insert(kid, PublicKey::from_bytes(&entry.public_key)?)?;
        }
        Ok(keys)
    }
}

fn strictly_ascending(entries: &[KeyListEntry]) -> bool {
    entries.windows(2).all(|pair| pair[0].kid < pair[1].kid)
}

const EMBEDDED_KEYS: &[(u16, [u8; PUBLIC_KEY_LEN])] = &[
    (
        AUTH_KID_MIN,
        [
            0xd0, 0x4a, 0xb2, 0x32, 0x74, 0x2b, 0xb4, 0xab, 0x3a, 0x13, 0x68, 0xbd, 0x46, 0x15,
            0xe4, 0xe6, 0xd0, 0x22, 0x4a, 0xb7, 0x1a, 0x01, 0x6b, 0xaf, 0x85, 0x20, 0xa3, 0x32,
            0xc9, 0x77, 0x87, 0x37,
        ],
    ),
    (
        LICENSE_KID_MIN,
        [
            0xa0, 0x9a, 0xa5, 0xf4, 0x7a, 0x67, 0x59, 0x80, 0x2f, 0xf9, 0x55, 0xf8, 0xdc, 0x2d,
            0x2a, 0x14, 0xa5, 0xc9, 0x9d, 0x23, 0xbe, 0x97, 0xf8, 0x64, 0x12, 0x7f, 0xf9, 0x38,
            0x34, 0x55, 0xa4, 0xf0,
        ],
    ),
];

fn write_hex(formatter: &mut fmt::Formatter<'_>, bytes: &[u8]) -> fmt::Result {
    bytes
        .iter()
        .try_for_each(|byte| write!(formatter, "{byte:02x}"))
}

#[cfg(test)]
mod keys {
    mod tests {
        use super::super::{
            AUTH_ARTIFACT_LIFETIME_SECS, AUTH_KID_MIN, KeyId, KeyList, KeyListEntry, KeyPurpose,
            KeySet, LICENSE_ARTIFACT_LIFETIME_SECS, LICENSE_KID_MIN, PublicKey, PublicKeySet,
            RETIRED_KEY_OVERLAP_SECS, RegisteredKid, auth_retired_at, license_retired_at,
        };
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
        fn reserved_kid_zero_is_refused_by_insert() {
            let mut keys = KeySet::new();
            assert_eq!(
                keys.insert(RegisteredKid(0), key(1).public_key()),
                Err(Error::InvalidKid(RegisteredKid(0)))
            );
            assert!(keys.is_empty());
        }

        #[test]
        fn retired_kid_stops_verifying() {
            let old = key(0x11);
            let new = key(0x22);
            let mut keys = KeySet::new();
            keys.insert(RegisteredKid(1), old.public_key()).unwrap();
            keys.insert(RegisteredKid(2), new.public_key()).unwrap();

            let last_issuance = 1_700_000_000;
            let retired_at = auth_retired_at(last_issuance);
            assert_eq!(
                retired_at,
                last_issuance + AUTH_ARTIFACT_LIFETIME_SECS + RETIRED_KEY_OVERLAP_SECS
            );

            let old_artifact = old.sign(b"session-token");
            let new_artifact = new.sign(b"session-token");
            let last_artifact_expiry = last_issuance + AUTH_ARTIFACT_LIFETIME_SECS;
            assert!(last_artifact_expiry < retired_at);

            // Both keys verify throughout the overlap window.
            keys.verify(RegisteredKid(1), b"session-token", &old_artifact)
                .unwrap();
            keys.verify(RegisteredKid(2), b"session-token", &new_artifact)
                .unwrap();

            // After the deadline the old kid is removed from the embedded set.
            assert_eq!(keys.remove(RegisteredKid(1)), Some(old.public_key()));
            assert_eq!(
                keys.verify(RegisteredKid(1), b"session-token", &old_artifact),
                Err(Error::UnknownKid(RegisteredKid(1)))
            );
            keys.verify(RegisteredKid(2), b"session-token", &new_artifact)
                .unwrap();
        }

        #[test]
        fn unknown_kid_fails_closed() {
            let newer = key(0x99);
            let signature = newer.sign(b"artifact-from-a-newer-release");
            let unknown = RegisteredKid(2);
            assert_eq!(
                PublicKeySet::embedded().verify(
                    unknown,
                    b"artifact-from-a-newer-release",
                    &signature
                ),
                Err(Error::UnknownKid(unknown))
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

        #[test]
        fn kid_ranges_split_auth_and_license_sets() {
            assert_eq!(RegisteredKid(0).purpose(), None);
            assert_eq!(
                RegisteredKid(AUTH_KID_MIN).purpose(),
                Some(KeyPurpose::Auth)
            );
            assert_eq!(
                RegisteredKid(LICENSE_KID_MIN - 1).purpose(),
                Some(KeyPurpose::Auth)
            );
            assert_eq!(
                RegisteredKid(LICENSE_KID_MIN).purpose(),
                Some(KeyPurpose::License)
            );
            assert_eq!(RegisteredKid(u16::MAX).purpose(), Some(KeyPurpose::License));
            assert_eq!(KeyPurpose::Auth.first_kid(), AUTH_KID_MIN);
            assert_eq!(KeyPurpose::License.first_kid(), LICENSE_KID_MIN);
        }

        #[test]
        fn retired_key_deadlines_follow_the_purpose_rule() {
            assert_eq!(AUTH_ARTIFACT_LIFETIME_SECS, 900);
            assert_eq!(LICENSE_ARTIFACT_LIFETIME_SECS, 365 * 24 * 60 * 60);
            assert_eq!(RETIRED_KEY_OVERLAP_SECS, 86_400);
            assert_eq!(auth_retired_at(1_000), 1_000 + 900 + 86_400);
            assert_eq!(license_retired_at(2_000), 2_000 + 86_400);
            assert_eq!(auth_retired_at(u64::MAX), u64::MAX);
            assert_eq!(license_retired_at(u64::MAX), u64::MAX);
        }

        #[test]
        fn embedded_has_both_purpose_separated_sets() {
            let embedded = PublicKeySet::embedded();
            assert_eq!(embedded.len(), 2);
            assert_eq!(
                embedded.ids().collect::<Vec<_>>(),
                vec![RegisteredKid(AUTH_KID_MIN), RegisteredKid(LICENSE_KID_MIN)]
            );
        }

        #[derive(serde::Deserialize)]
        struct Fixture {
            key: Vec<FixtureKey>,
        }

        #[derive(serde::Deserialize)]
        struct FixtureKey {
            purpose: String,
            kid: u16,
            #[serde(default)]
            seed: Option<String>,
            public_key: String,
        }

        fn from_hex<const N: usize>(text: &str) -> [u8; N] {
            assert_eq!(text.len(), 2 * N, "hex length");
            std::array::from_fn(|index| {
                u8::from_str_radix(&text[2 * index..2 * index + 2], 16).expect("hex digit")
            })
        }

        #[test]
        fn embedded_matches_checked_in_fixture() {
            let fixture: Fixture =
                toml::from_str(include_str!("../tests/fixtures/embedded_keys.toml"))
                    .expect("embedded key fixture parses");
            let embedded = PublicKeySet::embedded();
            assert_eq!(fixture.key.len(), embedded.len());
            for item in fixture.key {
                let expected_purpose = match item.purpose.as_str() {
                    "auth" => KeyPurpose::Auth,
                    "license" => KeyPurpose::License,
                    other => panic!("unknown fixture purpose {other}"),
                };
                let kid = RegisteredKid(item.kid);
                assert_eq!(kid.purpose(), Some(expected_purpose));
                let public_key = from_hex::<32>(&item.public_key);
                let fixture_key = PublicKey::from_bytes(&public_key).unwrap();
                assert_eq!(embedded.get(kid), Ok(&fixture_key));
                if let Some(seed) = item.seed {
                    let derived = SigningKey::from_seed(&from_hex::<32>(&seed)).public_key();
                    assert_eq!(derived.as_bytes(), &public_key);
                }
            }
        }

        #[test]
        fn key_list_round_trips_and_validates() {
            let list = KeyList::from_set(PublicKeySet::embedded());
            assert_eq!(list.entries().len(), 2);
            let encoded = list.encode();
            let decoded = KeyList::decode(&encoded).unwrap();
            assert_eq!(decoded, list);
            let set = decoded.key_set().unwrap();
            assert_eq!(set.len(), 2);

            assert!(KeyList::decode(&[0xff, 0xff]).is_err());

            let bad_kid = KeyList::from_entries(vec![KeyListEntry {
                kid: 0,
                public_key: *key(1).public_key().as_bytes(),
            }]);
            assert!(bad_kid.key_set().is_err());
        }

        #[test]
        fn key_list_decode_requires_strictly_ascending_unique_kids() {
            let entry = |kid| KeyListEntry {
                kid,
                public_key: *key(1).public_key().as_bytes(),
            };

            let unsorted = KeyList {
                entries: vec![entry(32768), entry(1)],
            };
            assert!(matches!(
                KeyList::decode(&unsorted.encode()),
                Err(Error::InvalidKeyList(_))
            ));

            let duplicate = KeyList {
                entries: vec![entry(1), entry(1)],
            };
            assert!(matches!(
                KeyList::decode(&duplicate.encode()),
                Err(Error::InvalidKeyList(_))
            ));

            let sorted = KeyList::from_entries(vec![entry(32768), entry(1)]);
            assert_eq!(
                sorted.entries().iter().map(|e| e.kid).collect::<Vec<_>>(),
                vec![1, 32768]
            );
            let duplicates = KeyList::from_entries(vec![entry(1), entry(1)]);
            assert!(duplicates.key_set().is_err());
        }
    }
}
