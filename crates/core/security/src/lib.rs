//! Security controls: limits, audit records, admission, rate limiting and
//! signed credentials.
//!
//! # Owns
//! The crate-wide defaults ([`Limits`]) that every later control reads, the
//! rate-limited audit emitter ([`AuditEmitter`]), the token-bucket
//! [`RateLimiter`] used by event, control and join paths, the
//! [`Gate`] that says who may join by the settings of the operator (ADR-0041), the [`RedemptionCache`] for single-use join
//! ticket nonces (security.md §1, §5.1, §7.2), the [`DeclaredEvents`] of a
//! resource and the validation of their payloads (security.md §5.1), the
//! [`CapabilitySet`] a resource is granted (security.md §5.3), the [`AcePolicy`]
//! that says what a player may do (scripting.md §10.8), and the Ed25519
//! primitive, the fail-closed [`KeySet`] and the signed envelope every
//! credential shares (security.md §7, §9), the [`Bans`] of a server
//! (services.md §4.1), its [`ServerIdentity`] (services.md §5), and the signed messages of a
//! server to the master list (module `listing`, services.md §6), and the client of the central
//! services (module `services`, behind the feature of that name).
//!
//! # Must not
//! Perform I/O other than the identity file, the ban list and the requests of `services`, touch the game, or depend on
//! an adapter or app (layering rule 1). Restate a wire cap owned by `sixm-proto::limits`. Use `unsafe`.
//!
//! # Depends on
//! `sixm-common` for shared ids ([`sixm_common::SessionId`]), `sixm-proto` for
//! the wire caps ([`sixm_proto::limits`]), `sixm-net` for the admission seam
//! and the key fingerprint, and `sixm-telemetry` for the injected [`sixm_telemetry::Clock`].
//!
//! # Entry points
//! [`Error`] and [`Result`] (module `error`), [`Limits`] (module `config`),
//! [`AuditEmitter`], [`AuditKind`], [`AuditRecord`] and [`AuditSubject`]
//! (module `audit`), [`BucketKey`], [`EventId`], [`RateLimiter`],
//! [`RatePolicy`] and [`ResourceId`] (module `rate`), [`Accounts`] and
//! [`Gate`] (module `admission`), [`RedemptionCache`] and
//! [`ReplayError`] (module `redemption`), [`DeclaredEvents`],
//! [`EventDeclaration`], [`EventSchema`], [`Payload`], [`Scalar`], [`Value`] and
//! [`SchemaViolation`] (module `event`), [`Capability`], [`CapabilitySet`],
//! [`ResourceMode`], [`GrantRule`] and [`MissingGrants`] (module `capability`), [`Principal`], [`AceRule`],
//! [`AcePolicy`] and [`AceSet`] (module `ace`), [`Bans`] and [`Ban`] (module `ban`), [`Fingerprint`], [`KeyId`],
//! [`KeySet`], [`PublicKey`], [`RegisteredKid`], [`PublicKeySet`], [`KeyList`] and
//! [`RETIRED_KEY_OVERLAP_SECS`] (module `key`),
//! [`SigningKey`] and [`verify_detached`] (module `signature`),
//! [`ServerIdentity`] and [`IdentityError`] (module `identity`), and
//! [`EnvelopeLayout`], [`Envelope`], [`Validity`], [`SessionClaims`]
//! and [`TicketClaims`] (module `token`).
#![forbid(unsafe_code)]

pub mod ace;
pub mod admission;
pub mod audit;
pub mod ban;
pub mod capability;
pub mod config;
pub mod error;
pub mod event;
pub mod identity;
pub mod key;
pub mod listing;
mod private_file;
pub mod rate;
pub mod redemption;
pub mod services;
pub mod signature;
pub mod token;

pub use ace::{AceError, AcePolicy, AceRule, AceSet, Membership, Principal};
pub use admission::{Accounts, Gate};
pub use audit::{AuditEmitter, AuditKind, AuditRecord, AuditSubject};
pub use ban::{Ban, BanError, Bans, MAX_BAN_REASON, MAX_BANS};
pub use capability::{
    Capability, CapabilitySet, Grant, GrantRule, MissingGrants, NEEDED_BY, ResourceMode, Side,
    UnknownCapability,
};
pub use config::Limits;
pub use error::{Error, Result};
pub use event::decode::{ListValue, Payload, Scalar};
pub use event::encode::{EncodedPayload, Value};
pub use event::schema::{
    DeclarationError, ElementType, Field, FieldType, FloatKind, FloatRange, IntKind, IntRange,
    TextBounds,
};
pub use event::violation::{FieldName, SchemaViolation, ViolationKind};
pub use event::{DeclaredEvents, Direction, EventDeclaration, EventSchema, Lookup, PayloadSchema};
pub use identity::{IdentityError, ServerIdentity};
pub use key::{
    AUTH_ARTIFACT_LIFETIME_SECS, KeyAddress, KeyId, KeyList, KeyListEntry, KeySet, PublicKey,
    PublicKeySet, RETIRED_KEY_OVERLAP_SECS, RegisteredKid, auth_retired_at,
};
pub use rate::{BucketKey, EventId, RateLimiter, RatePolicy, ResourceId};
pub use redemption::{RedemptionCache, ReplayError};
pub use signature::{SIGNATURE_LEN, SigningKey, verify_detached};
pub use sixm_net::identity::ServerAddress;
pub use sixm_net::{Fingerprint, PlayerId};
pub use token::session::{SESSION_TOKEN_LEN, SessionClaims};
pub use token::ticket::{JOIN_TICKET_LEN, TicketClaims};
pub use token::{Envelope, EnvelopeLayout, MAX_CLOCK_SKEW_SECS, Validity, clock_skew_secs};
