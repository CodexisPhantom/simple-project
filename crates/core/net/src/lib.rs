//! Transport, datagrams and reliable streams for SixM.
//!
//! # Owns
//! The replacement seam ([`Transport`], [`ConnectionLike`] and [`Listener`]), the
//! QUIC implementation behind it ([`QuinnTransport`] and [`QuinnConnection`]), the
//! datagram payload cap and allocation-free receive buffer ([`Datagram`]), the
//! reliable length-prefixed stream channel ([`Stream`]) (networking.md §2, D16),
//! the pinned server keys and trust on first use (module `identity`),
//! the netcode recording of what crosses that seam (module `record`),
//! a slow and lossy link in front of that seam, for bot runs and tests (module `sim`),
//! the bounded queues to and from the simulation thread (module `queue`), and the received
//! datagrams of a client with their flood limit (module `inbox`),
//! the `Hello`/`Welcome`/`Reject` exchange and its gate order (module `handshake`),
//! the admission gate, the 30 s post-disconnect retention and the per-IP
//! connection rate bucket (networking.md §2.4, §3). Half-open stub caps and
//! the handshake timeout are owned by the transport listener ([`quic`]). The
//! throwaway M1 spike 6 probe helper lives in module `probe` behind the `spike`
//! feature.
//!
//! # Must not
//! Name `quinn` types outside `quic.rs`; `identity.rs` only reads certificates with its `rustls`. Define the wire message layout; that is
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
//! [`NetError`] and [`Result`] (module `error`), [`NetConfig`] (module
//! `config`), [`Transport`], [`ConnectionLike`]
//! and [`Listener`] (module `transport`), [`QuinnTransport`], [`QuinnConnection`],
//! [`ServerIdentity`] and [`CertificateVerifier`] (module `quic`), [`PinStore`],
//! [`PinnedServer`] and [`Fingerprint`] (module `identity`), [`Datagram`]
//! and [`clamp_datagram_payload`] (module `datagram`), [`Stream`] (module
//! `stream`), [`handshake::accept`] and [`handshake::join`] (module `handshake`),
//! [`queue::queue`] (module `queue`), [`inbox::inbox`] (module `inbox`),
//! [`record::Recording`], [`record::RecordReader`] and [`record::Replay`] (module `record`),
//! [`sim::SimTransport`] (module `sim`), [`AdmissionMode`], [`TokenVerifier`], [`DevAuth`], [`AuthRefusal`]
//! and [`VerifiedIdentity`] (module `auth`), [`Session`], [`SessionRegistry`],
//! [`AdmissionPolicy`], [`Admission`], [`Rejection`], [`ConnectionRefusal`],
//! [`PlayerId`] and [`BuildId`] (module `session`), and the `probe` module behind
//! the `spike` feature.
#![forbid(unsafe_code)]

pub mod auth;
pub mod config;
pub mod datagram;
pub mod error;
pub mod handshake;
pub mod identity;
pub mod inbox;
#[cfg(feature = "spike")]
pub mod probe;
pub mod queue;
pub mod quic;
pub mod record;
pub mod session;
pub mod sim;
pub mod stream;
pub mod transport;

pub use auth::{AdmissionMode, AuthRefusal, DevAuth, TokenVerifier, VerifiedIdentity};
pub use config::NetConfig;
pub use datagram::{Datagram, clamp_datagram_payload};
pub use error::{NetError, Result};
pub use identity::{
    Fingerprint, IdentityError, InvalidFingerprint, Pin, PinFileError, PinStore, PinnedServer,
    ServerAddress,
};
pub use quic::{CertificateVerifier, QuinnConnection, QuinnTransport, ServerIdentity};
pub use session::{
    Admission, AdmissionPolicy, BuildId, CONNECTIONS_PER_MINUTE_PER_IP, ConnectionRefusal,
    InvalidBuildId, PlayerId, Rejection, SESSION_RETENTION_SECS, Session, SessionRegistry,
};
pub use stream::{Stream, StreamReader, StreamWriter};
pub use transport::{Closed, ConnectionLike, HalfOpen, Listener, Transport};
