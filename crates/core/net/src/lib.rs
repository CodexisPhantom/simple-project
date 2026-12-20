//! Transport, datagrams and reliable streams for SixM.
//!
//! # Owns
//! The replacement seam ([`Transport`], [`ConnectionLike`] and [`Listener`]), the
//! QUIC implementation behind it ([`QuinnTransport`] and [`QuinnConnection`]), the
//! datagram payload cap and allocation-free receive buffer ([`Datagram`]), and the
//! reliable length-prefixed stream channel ([`Stream`]) (networking.md §2, D16).
//!
//! # Must not
//! Name `quinn` types outside `quic.rs`. Define the wire message layout; that is
//! `sixm-proto`. Know the game or the world. Use `unsafe`.
//!
//! # Depends on
//! `sixm-proto` for the ALPN identifier, the protocol port and the wire limits
//! (`MAX_DATAGRAM_PAYLOAD`, `TARGET_DATAGRAM_PAYLOAD`, `MAX_CONTROL_FRAME`), and
//! `sixm-common` for shared ids. External dependencies: `quinn`, `tokio` and
//! `thiserror`.
//!
//! # Entry points
//! [`NetError`] and [`Result`] (module `error`), [`NetConfig`] (module `config`),
//! [`Transport`], [`ConnectionLike`] and [`Listener`] (module `transport`),
//! [`QuinnTransport`], [`QuinnConnection`], [`ServerIdentity`] and
//! [`CertificateVerifier`] (module `quic`), [`Datagram`] and
//! [`clamp_datagram_payload`] (module `datagram`), and [`Stream`] (module
//! `stream`).
#![forbid(unsafe_code)]

pub mod config;
pub mod datagram;
pub mod error;
pub mod quic;
pub mod stream;
pub mod transport;

pub use config::NetConfig;
pub use datagram::{Datagram, clamp_datagram_payload};
pub use error::{NetError, Result};
pub use quic::{CertificateVerifier, QuinnConnection, QuinnTransport, ServerIdentity};
pub use stream::Stream;
pub use transport::{ConnectionLike, Listener, Transport};
