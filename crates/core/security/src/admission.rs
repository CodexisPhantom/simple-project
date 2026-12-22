//! Admission policy: the three modes, the 8-player cap and the refusal reason.
//!
//! `sixm-net` owns the handshake order and calls an [`AdmissionPolicy`] via its
//! own trait of the same name; this module implements that trait. The
//! developer-mode cap is data (the `[net] max_players` setting, default 8),
//! while a licensed server's limit comes from the license certificate's
//! `max_players` field and never from server config (D9, ADR-0009).

use sixm_net::Rejection;
use sixm_proto::Hello;

pub use sixm_net::auth::AdmissionMode;

/// Default developer-mode player cap (D9, ADR-0009).
pub const DEFAULT_MAX_PLAYERS: u16 = 8;

/// Number of admitted sessions; retained sessions after a disconnect do not
/// count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct PlayerCount(usize);

impl PlayerCount {
    /// Wraps a session count.
    pub const fn new(count: usize) -> Self {
        Self(count)
    }

    /// The count as a plain `usize`.
    pub const fn get(self) -> usize {
        self.0
    }
}

impl From<usize> for PlayerCount {
    fn from(count: usize) -> Self {
        Self(count)
    }
}

impl From<PlayerCount> for usize {
    fn from(count: PlayerCount) -> Self {
        count.0
    }
}

/// The admission-facing view of a license certificate.
///
/// The signed certificate is [`LicenseClaims`](crate::LicenseClaims); admission
/// only reads `max_players`, with `0` meaning uncapped (services.md §3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LicenseCertificate {
    /// License player cap; `0` means uncapped.
    pub max_players: u32,
}

impl LicenseCertificate {
    /// Builds the admission view of a certificate.
    pub const fn new(max_players: u32) -> Self {
        Self { max_players }
    }
}

/// Why admission refused a join.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdmissionRefusal {
    /// The server is full at `limit` players.
    Capacity {
        /// Effective player capacity that refused the join.
        limit: u16,
    },
    /// Credential missing or not accepted in the active mode.
    Auth,
    /// Account or local id is banned (produced by the M8 ban list).
    Banned,
}

impl AdmissionRefusal {
    /// Maps the refusal to the transport-level rejection.
    pub const fn rejection(self) -> Rejection {
        match self {
            Self::Capacity { limit } => Rejection::Capacity { limit },
            Self::Auth => Rejection::Auth,
            Self::Banned => Rejection::Banned,
        }
    }
}

/// Effective admission policy built from config and, when licensed, a
/// certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdmissionPolicy {
    mode: AdmissionMode,
    max_players: u16,
    certificate: Option<LicenseCertificate>,
}

impl AdmissionPolicy {
    /// Builds a policy for `mode` with the developer-mode `max_players` cap.
    ///
    /// Licensed mode without a certificate fails closed (capacity `0`) until
    /// [`with_certificate`](Self::with_certificate) supplies one.
    pub const fn new(mode: AdmissionMode, max_players: u16) -> Self {
        Self {
            mode,
            max_players,
            certificate: None,
        }
    }

    /// Attaches a license certificate to a licensed policy.
    pub const fn with_certificate(mut self, certificate: LicenseCertificate) -> Self {
        self.certificate = Some(certificate);
        self
    }

    /// Builds a developer-mode policy with the configured player cap.
    pub const fn developer(max_players: u16) -> Self {
        Self::new(AdmissionMode::Developer, max_players)
    }

    /// Builds an offline/LAN policy with the configured player cap.
    pub const fn offline(max_players: u16) -> Self {
        Self::new(AdmissionMode::Offline, max_players)
    }

    /// Builds a licensed policy whose limit comes from `certificate`.
    pub const fn licensed(certificate: LicenseCertificate) -> Self {
        Self::new(AdmissionMode::Licensed, 0).with_certificate(certificate)
    }

    /// The active mode.
    pub const fn mode(&self) -> AdmissionMode {
        self.mode
    }

    /// Effective capacity; `None` means uncapped (`max_players == 0` on a
    /// license).
    ///
    /// Developer and offline modes use config's `max_players`, with `0`
    /// falling back to the documented default of 8. Licensed mode uses the
    /// certificate's `max_players` and ignores server config.
    pub fn capacity(&self) -> Option<u32> {
        match self.mode {
            AdmissionMode::Licensed => match self.certificate {
                Some(certificate) if certificate.max_players == 0 => None,
                Some(certificate) => Some(certificate.max_players),
                // Fail closed: a licensed policy without a certificate admits nobody.
                None => Some(0),
            },
            AdmissionMode::Developer | AdmissionMode::Offline => {
                let configured = if self.max_players == 0 {
                    DEFAULT_MAX_PLAYERS
                } else {
                    self.max_players
                };
                Some(u32::from(configured))
            }
        }
    }

    /// Checks whether one more player fits under the effective capacity.
    pub fn check(&self, players: PlayerCount) -> Result<(), AdmissionRefusal> {
        if let Some(limit) = self.capacity()
            && players.get() >= limit as usize
        {
            return Err(AdmissionRefusal::Capacity {
                limit: u16::try_from(limit).unwrap_or(u16::MAX),
            });
        }
        Ok(())
    }

    /// Admission decision for one join; capacity only, because credential
    /// verification runs first through `sixm-net`'s token verifier.
    pub fn admit(&self, _hello: &Hello, players: PlayerCount) -> Result<(), AdmissionRefusal> {
        self.check(players)
    }
}

impl sixm_net::AdmissionPolicy for AdmissionPolicy {
    fn mode(&self) -> AdmissionMode {
        Self::mode(self)
    }

    fn capacity(&self) -> Option<usize> {
        Self::capacity(self).map(|limit| usize::try_from(limit).unwrap_or(usize::MAX))
    }

    fn admit(&self, hello: &Hello, players: usize) -> Result<(), Rejection> {
        Self::admit(self, hello, PlayerCount::new(players)).map_err(AdmissionRefusal::rejection)
    }
}
