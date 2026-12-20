//! Transport, datagrams and reliable streams for SixM.
//!
//! # Owns
//! The replacement seam ([`Transport`], [`ConnectionLike`] and [`Listener`]), the
//! QUIC implementation behind it ([`QuinnTransport`] and [`QuinnConnection`]), the
//! datagram payload cap and allocation-free receive buffer ([`Datagram`]), the
//! reliable length-prefixed stream channel ([`Stream`]) (networking.md §2, D16),
//! the admission gate, the 30 s post-disconnect retention, the half-open stub
//! registry and the per-IP connection bucket (networking.md §2.4, §3).
//!
//! # Must not
//! Name `quinn` types outside `quic.rs`. Define the wire message layout; that is
//! `sixm-proto`. Know the game or the world. Depend on `sixm-security` or
//! `sixm-server` (rules 1 and D16); the server supplies the admission policy
//! through [`AdmissionPolicy`]. Use `unsafe`.
//!
//! # Depends on
//! `sixm-proto` for the ALPN identifier, the protocol port and the wire limits
//! (`MAX_DATAGRAM_PAYLOAD`, `TARGET_DATAGRAM_PAYLOAD`, `MAX_CONTROL_FRAME`),
//! the `Hello`/`Reject` types, `sixm-common` for shared ids, and `sixm-telemetry`
//! for the injected [`sixm_telemetry::Clock`]. External dependencies: `quinn`,
//! `tokio` and `thiserror`.
//!
//! # Entry points
//! [`NetError`] and [`Result`] (module `error`), [`NetConfig`] and
//! [`DEFAULT_MAX_PLAYERS`] (module `config`), [`Transport`], [`ConnectionLike`]
//! and [`Listener`] (module `transport`), [`QuinnTransport`], [`QuinnConnection`],
//! [`ServerIdentity`] and [`CertificateVerifier`] (module `quic`), [`Datagram`]
//! and [`clamp_datagram_payload`] (module `datagram`), [`Stream`] (module
//! `stream`), [`AdmissionMode`], [`TokenVerifier`], [`DevAuth`], [`AuthRefusal`]
//! and [`VerifiedIdentity`] (module `auth`), and [`Session`], [`SessionRegistry`],
//! [`AdmissionPolicy`], [`Admission`], [`Rejection`], [`ConnectionRefusal`],
//! [`PlayerId`] and [`BuildId`] (module `session`).
#![forbid(unsafe_code)]

pub mod auth;
pub mod config;
pub mod datagram;
pub mod error;
pub mod quic;
pub mod session;
pub mod stream;
pub mod transport;

pub use auth::{AdmissionMode, AuthRefusal, DevAuth, TokenVerifier, VerifiedIdentity};
pub use config::{DEFAULT_MAX_PLAYERS, NetConfig};
pub use datagram::{Datagram, clamp_datagram_payload};
pub use error::{NetError, Result};
pub use quic::{CertificateVerifier, QuinnConnection, QuinnTransport, ServerIdentity};
pub use session::{
    Admission, AdmissionPolicy, BuildId, CONNECTIONS_PER_MINUTE_PER_IP, ConnectionRefusal,
    HANDSHAKE_TIMEOUT_SECS, MAX_STUBS_PER_IP, PlayerId, Rejection, SESSION_RETENTION_SECS,
    STUB_CAP_MULTIPLIER, STUB_CAP_SLACK, STUB_MAX_BYTES, Session, SessionRegistry,
};
pub use stream::Stream;
pub use transport::{ConnectionLike, Listener, Transport};
