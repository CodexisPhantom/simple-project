//! Which server certificate is trusted: key pinning and trust on first use
//! (security.md §7.3).
//!
//! A server is its key. Its identity is the [`Fingerprint`] of the public key in
//! its certificate, stored once per `(host, port)` in a [`PinStore`]. There is no
//! certificate authority: a server without a pin is refused, and the refusal
//! carries the fingerprint for the user to confirm.

use std::collections::BTreeMap;
use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;
use std::sync::{Mutex, PoisonError};

use quinn::rustls::pki_types::CertificateDer;
use quinn::rustls::server::ParsedCertificate;
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::quic::CertificateVerifier;

/// SHA-256 of a key's DER `SubjectPublicKeyInfo`, the value certificate
/// pinning compares and the server console prints (security.md §7.3).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    /// Wraps a fingerprint read from a file or a message.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// The fingerprint of a DER `SubjectPublicKeyInfo`.
    pub fn of_spki(der: &[u8]) -> Self {
        Self(Sha256::digest(der).into())
    }

    /// The fingerprint of an Ed25519 public key, such as the list of the services has it.
    pub fn of_ed25519(key: &[u8; 32]) -> Self {
        // RFC 8410: the same twelve bytes stand before every such key.
        const HEAD: [u8; 12] = [0x30, 0x2a, 0x30, 5, 6, 3, 0x2b, 0x65, 0x70, 3, 0x21, 0];
        Self::of_spki(&[&HEAD, &key[..]].concat())
    }

    /// The fingerprint of the key in a DER certificate.
    pub fn of_certificate(der: &[u8]) -> Result<Self, IdentityError> {
        let der = CertificateDer::from(der);
        let certificate = ParsedCertificate::try_from(&der)
            .map_err(|error| IdentityError::Malformed(error.to_string()))?;
        Ok(Self::of_spki(&certificate.subject_public_key_info()))
    }

    /// The fingerprint bytes.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0
            .iter()
            .try_for_each(|byte| write!(formatter, "{byte:02x}"))
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Fingerprint({self})")
    }
}

/// Text that is not 64 hexadecimal digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("a fingerprint is 64 hexadecimal digits")]
pub struct InvalidFingerprint;

impl FromStr for Fingerprint {
    type Err = InvalidFingerprint;

    fn from_str(text: &str) -> Result<Self, InvalidFingerprint> {
        let digits = text.as_bytes();
        if digits.len() != 64 {
            return Err(InvalidFingerprint);
        }
        let digit = |byte: u8| char::from(byte).to_digit(16).ok_or(InvalidFingerprint);
        let mut bytes = [0; 32];
        for (byte, [high, low]) in bytes.iter_mut().zip(digits.as_chunks().0) {
            // Two hexadecimal digits always fit a byte.
            *byte = (digit(*high)? << 4 | digit(*low)?) as u8;
        }
        Ok(Self(bytes))
    }
}

/// The `(host, port)` a pin belongs to, as the user named it: SixM has no
/// DNS-based identity, so a server that moves is confirmed again.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ServerAddress {
    host: String,
    port: u16,
}

impl ServerAddress {
    /// Normalises `host`, so that two spellings of one name share a pin. `None`
    /// if it is empty or has a character no host name or IP address has.
    pub fn new(host: &str, port: u16) -> Option<Self> {
        let bare = host
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
            .unwrap_or(host);
        let host = match bare.parse::<IpAddr>() {
            Ok(ip) => ip.to_string(),
            Err(_) => bare.strip_suffix('.').unwrap_or(bare).to_lowercase(),
        };
        let allowed = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '%');
        (!host.is_empty() && host.chars().all(allowed)).then_some(Self { host, port })
    }

    /// The name or the IP address, without brackets.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The UDP port.
    pub fn port(&self) -> u16 {
        self.port
    }
}

impl fmt::Display for ServerAddress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host.contains(':') {
            write!(formatter, "[{}]:{}", self.host, self.port)
        } else {
            write!(formatter, "{}:{}", self.host, self.port)
        }
    }
}

/// Why a server's certificate is not trusted. The connection is refused in every
/// case.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum IdentityError {
    /// Nothing is pinned for this address. Pin `presented` once the user has
    /// confirmed it, then connect again.
    #[error("no fingerprint is pinned for {address}, which presented {presented}")]
    New {
        /// The server that was contacted.
        address: ServerAddress,
        /// The fingerprint of its certificate.
        presented: Fingerprint,
    },
    /// The server has another key than the pinned one. Never offer to continue:
    /// this is what an impostor looks like.
    #[error(
        "pinned fingerprint does not match for {address}: pinned {pinned}, presented {presented}"
    )]
    Changed {
        /// The server that was contacted.
        address: ServerAddress,
        /// The fingerprint it is known by.
        pinned: Fingerprint,
        /// The fingerprint of the certificate it presented.
        presented: Fingerprint,
    },
    /// The certificate could not be read, so nothing was compared.
    #[error("the server's certificate cannot be read: {0}")]
    Malformed(String),
}

/// A stored fingerprint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pin {
    /// The key the server must have.
    pub fingerprint: Fingerprint,
    /// When it was first confirmed, in milliseconds since the Unix epoch.
    pub first_seen_unix_ms: i64,
}

/// The pinned servers, one line of text each. The caller owns the file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PinStore {
    pins: BTreeMap<ServerAddress, Pin>,
}

/// A pin file that cannot be trusted. It is refused whole: skipping a line would
/// turn a known server into a new one, and hide a changed key.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("pin file line {line}: {reason}")]
pub struct PinFileError {
    /// The line, from 1.
    pub line: usize,
    /// What is wrong with it.
    pub reason: &'static str,
}

impl PinStore {
    /// The pin of a server.
    pub fn get(&self, address: &ServerAddress) -> Option<&Pin> {
        self.pins.get(address)
    }

    /// Pins a server the user confirmed. Pinning the same key again keeps the
    /// first date; another key is refused until [`forget`](Self::forget).
    pub fn pin(
        &mut self,
        address: ServerAddress,
        fingerprint: Fingerprint,
        now_unix_ms: i64,
    ) -> Result<(), IdentityError> {
        if let Some(known) = self.pins.get(&address) {
            return compare(&address, Some(known.fingerprint), fingerprint);
        }
        let pin = Pin {
            fingerprint,
            first_seen_unix_ms: now_unix_ms,
        };
        self.pins.insert(address, pin);
        Ok(())
    }

    /// Removes the pin of a server, and returns it.
    pub fn forget(&mut self, address: &ServerAddress) -> Option<Pin> {
        self.pins.remove(address)
    }
}

/// Writes the file form: `host port fingerprint first-seen` on each line.
impl fmt::Display for PinStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.pins.iter().try_for_each(|(address, pin)| {
            writeln!(
                formatter,
                "{} {} {} {}",
                address.host, address.port, pin.fingerprint, pin.first_seen_unix_ms
            )
        })
    }
}

impl FromStr for PinStore {
    type Err = PinFileError;

    fn from_str(text: &str) -> Result<Self, PinFileError> {
        let mut pins = BTreeMap::new();
        for (index, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let refuse = |reason| PinFileError {
                line: index + 1,
                reason,
            };
            let mut fields = line.split_whitespace();
            let (Some(host), Some(port), Some(fingerprint), Some(first_seen), None) = (
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
            ) else {
                return Err(refuse("expected host, port, fingerprint and date"));
            };
            let port = port.parse().map_err(|_| refuse("invalid port"))?;
            let address = ServerAddress::new(host, port).ok_or_else(|| refuse("invalid host"))?;
            let pin = Pin {
                fingerprint: fingerprint
                    .parse()
                    .map_err(|_| refuse("invalid fingerprint"))?,
                first_seen_unix_ms: first_seen.parse().map_err(|_| refuse("invalid date"))?,
            };
            if pins.insert(address, pin).is_some() {
                return Err(refuse("this server is pinned twice"));
            }
        }
        Ok(Self { pins })
    }
}

/// The verifier of one connection: trusts the pinned key of `address`, and
/// nothing else.
#[derive(Debug)]
pub struct PinnedServer {
    address: ServerAddress,
    pinned: Option<Fingerprint>,
    outcome: Mutex<Option<Result<(), IdentityError>>>,
}

impl PinnedServer {
    /// Expects the key `store` has for `address`. Without one every certificate
    /// is refused, as [`IdentityError::New`].
    pub fn new(store: &PinStore, address: ServerAddress) -> Self {
        let pinned = store.get(&address).map(|pin| pin.fingerprint);
        Self {
            address,
            pinned,
            outcome: Mutex::new(None),
        }
    }

    /// The verdict on the last certificate, for a caller whose `connect` failed.
    /// `None` when the server did not get as far as presenting one.
    pub fn outcome(&self) -> Option<Result<(), IdentityError>> {
        self.outcome
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl CertificateVerifier for PinnedServer {
    fn verify(&self, end_entity_der: &[u8]) -> Result<(), String> {
        let verdict = Fingerprint::of_certificate(end_entity_der)
            .and_then(|presented| compare(&self.address, self.pinned, presented));
        *self.outcome.lock().unwrap_or_else(PoisonError::into_inner) = Some(verdict.clone());
        verdict.map_err(|error| error.to_string())
    }
}

fn compare(
    address: &ServerAddress,
    pinned: Option<Fingerprint>,
    presented: Fingerprint,
) -> Result<(), IdentityError> {
    match pinned {
        Some(pinned) if pinned == presented => Ok(()),
        Some(pinned) => Err(IdentityError::Changed {
            address: address.clone(),
            pinned,
            presented,
        }),
        None => Err(IdentityError::New {
            address: address.clone(),
            presented,
        }),
    }
}

#[cfg(test)]
#[path = "identity/tests.rs"]
mod tests;
