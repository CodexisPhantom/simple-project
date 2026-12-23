//! The one error type of `sixm-security`.

use thiserror::Error;

use crate::capability::Capability;
use crate::event::schema::DeclarationError;
use crate::event::violation::SchemaViolation;
use crate::key::{KeyId, KeyPurpose, RegisteredKid};
use crate::rate::{BucketKey, EventId};
use crate::redemption::ReplayError;

/// Errors returned by fallible `sixm-security` operations.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum Error {
    /// A token bucket had no permit left for the key.
    #[error("rate limit exceeded for {key:?}; retry after {retry_after_us} us")]
    RateLimited {
        /// The bucket that refused the take.
        key: BucketKey,
        /// Microseconds until one permit is available again; `i64::MAX` when
        /// the policy never refills.
        retry_after_us: i64,
    },
    /// The signature does not verify: the message, the signature or the key
    /// differs from what was signed.
    #[error("invalid signature")]
    InvalidSignature,
    /// The bytes are not a usable Ed25519 public key.
    #[error("invalid public key")]
    InvalidPublicKey,
    /// No trusted services key has this `kid`.
    #[error("unknown kid {0}")]
    UnknownKid(RegisteredKid),
    /// The `kid` is outside the auth and license ranges (kid 0 is reserved).
    #[error("kid {0} is outside the auth and license ranges")]
    InvalidKid(RegisteredKid),
    /// No trusted self-certifying key has this identifier.
    #[error("unknown key_id {0}")]
    UnknownKeyId(KeyId),
    /// The `kid` already names a different trusted key.
    #[error("kid {0} already names another key")]
    DuplicateKid(RegisteredKid),
    /// The `kid` belongs to a different purpose set than the artifact requires.
    #[error("kid {kid} is not a {expected:?} key")]
    WrongKeyPurpose {
        /// The `kid` presented.
        kid: RegisteredKid,
        /// The purpose the artifact requires.
        expected: KeyPurpose,
    },
    /// A signing-key list could not be decoded or contained an invalid entry.
    #[error("invalid key list: {0}")]
    InvalidKeyList(String),
    /// The bytes are not the message that was expected.
    #[error("malformed message")]
    MalformedMessage,
    /// A fixed-width artifact had another length; no field was read.
    #[error("wrong length: expected {expected} bytes, got {actual}")]
    WrongLength {
        /// The documented length of the artifact.
        expected: usize,
        /// The length received.
        actual: usize,
    },
    /// The artifact's version byte is not the one this build reads.
    #[error("unsupported version {actual}, expected {expected}")]
    UnsupportedVersion {
        /// The version this build reads.
        expected: u8,
        /// The version byte received.
        actual: u8,
    },
    /// The artifact is past its expiry and the clock-skew allowance.
    #[error("expired at {expires_at}, now {now}")]
    Expired {
        /// Signed expiry, Unix seconds.
        expires_at: u64,
        /// The verifier's clock, Unix seconds.
        now: u64,
    },
    /// The artifact was issued further in the future than the clock-skew
    /// allowance.
    #[error("issued at {issued_at}, now {now}")]
    NotYetValid {
        /// Signed issue time, Unix seconds.
        issued_at: u64,
        /// The verifier's clock, Unix seconds.
        now: u64,
    },
    /// The ticket or certificate was signed for another server's key.
    #[error("signed for another server")]
    WrongServer,
    /// The ticket was already used, or the server cannot remember one more.
    #[error(transparent)]
    Replay(#[from] ReplayError),
    /// A resource declares an event that breaks a rule.
    #[error("event `{event}`: {reason}")]
    InvalidEvent {
        /// The declared event name.
        event: String,
        /// The rule it breaks.
        reason: DeclarationError,
    },
    /// A resource declares one event name twice.
    #[error("event `{event}` is declared twice")]
    DuplicateEvent {
        /// The declared event name.
        event: String,
    },
    /// No declaration has this name.
    #[error("event `{event}` is not declared")]
    UndeclaredEvent {
        /// The name asked for.
        event: String,
    },
    /// A message names an event id nobody declared.
    #[error("event id {} is not declared", .0.0)]
    UndeclaredEventId(EventId),
    /// A message travels against the declared direction of its event.
    #[error("event id {} is not sent in this direction", .0.0)]
    WrongDirection(EventId),
    /// A script calls a function its resource has no capability for.
    #[error("capability `{0}` is not granted")]
    CapabilityDenied(Capability),
    /// A payload does not match the schema of its event.
    #[error(transparent)]
    Schema(#[from] SchemaViolation),
}

/// The result type used by fallible `sixm-security` operations.
pub type Result<T> = std::result::Result<T, Error>;
