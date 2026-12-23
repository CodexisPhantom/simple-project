//! Identity material carried by a `Hello`: the token verifier seam and the
//! developer-mode verifier.
//!
//! `sixm-net` cannot depend on `sixm-security`, so the admission mode and the
//! verifier trait live here and are supplied by the server. The developer
//! verifier accepts a `dev_name` only in developer or offline mode; tickets
//! are verified by `sixm_security::admission`.

use sixm_proto::Hello;

/// Which admission mode the server is running in.
///
/// Re-exported by `sixm_security::admission` so both sides of the seam name
/// one type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AdmissionMode {
    /// A licensed server: join tickets only.
    Licensed,
    /// Developer mode: a `dev_name`, capped at 8 players by default (D9).
    Developer,
    /// Offline/LAN mode: same admission rules as developer mode.
    Offline,
}

impl AdmissionMode {
    /// Short label used in startup logs and diagnostics.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Licensed => "licensed",
            Self::Developer => "developer",
            Self::Offline => "offline",
        }
    }

    /// Whether a developer-mode name is an acceptable credential.
    pub const fn allows_dev_names(self) -> bool {
        matches!(self, Self::Developer | Self::Offline)
    }
}

/// Why the identity material of a `Hello` was refused (`0x13` auth reject).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuthRefusal {
    /// The `Hello` carried neither a join ticket nor a developer-mode name.
    MissingCredentials,
    /// A developer-mode name was empty.
    EmptyDevName,
    /// A developer-mode name was presented in a mode that does not allow it.
    DeveloperNameNotAllowed,
    /// Developer auth is disabled by configuration.
    DevAuthDisabled,
    /// A join ticket was presented to a server without a license, which cannot verify it.
    UnverifiedTicket,
    /// The join ticket is malformed, or no key of the services signed it.
    BadTicket,
    /// The join ticket is too old, or the two clocks are far apart.
    ExpiredTicket,
    /// The join ticket is for the key of another server.
    TicketForAnotherServer,
    /// The join ticket was used before: somebody may have copied it.
    ReplayedTicket,
}

impl AuthRefusal {
    /// Short label used in logs and diagnostics.
    pub const fn label(self) -> &'static str {
        match self {
            Self::MissingCredentials => "missing credentials",
            Self::EmptyDevName => "empty developer name",
            Self::DeveloperNameNotAllowed => "developer name not allowed in this mode",
            Self::DevAuthDisabled => "developer auth is disabled",
            Self::UnverifiedTicket => "a ticket, and the server has no license",
            Self::BadTicket => "bad ticket",
            Self::ExpiredTicket => "expired ticket",
            Self::TicketForAnotherServer => "ticket for another server",
            Self::ReplayedTicket => "ticket used twice",
        }
    }
}

/// The identity established by a successfully verified `Hello`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedIdentity {
    /// Developer-mode name, when admitted with a name.
    pub name: Option<String>,
    /// Account id from a verified join ticket; `None` in developer mode.
    pub account: Option<u128>,
}

/// Verifies the ticket or developer-mode name carried by a `Hello`.
pub trait TokenVerifier: Send + Sync {
    /// Checks the credential in `hello` for the active `mode`.
    fn verify(&self, hello: &Hello, mode: AdmissionMode) -> Result<VerifiedIdentity, AuthRefusal>;
}

/// Developer-mode verifier: accepts `dev_name` only when the mode allows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DevAuth {
    allow_dev_names: bool,
}

impl Default for DevAuth {
    fn default() -> Self {
        Self::new(true)
    }
}

impl DevAuth {
    /// Builds the verifier; `allow_dev_names` is the `[admission] dev_auth`
    /// setting. Licensed mode never accepts a developer name regardless.
    pub const fn new(allow_dev_names: bool) -> Self {
        Self { allow_dev_names }
    }

    /// Whether configuration permits developer-mode names.
    pub const fn allow_dev_names(&self) -> bool {
        self.allow_dev_names
    }
}

impl TokenVerifier for DevAuth {
    fn verify(&self, hello: &Hello, mode: AdmissionMode) -> Result<VerifiedIdentity, AuthRefusal> {
        if let Some(name) = &hello.dev_name {
            if !mode.allows_dev_names() {
                return Err(AuthRefusal::DeveloperNameNotAllowed);
            }
            if !self.allow_dev_names {
                return Err(AuthRefusal::DevAuthDisabled);
            }
            if name.is_empty() {
                return Err(AuthRefusal::EmptyDevName);
            }
            return Ok(VerifiedIdentity {
                name: Some(name.clone()),
                account: None,
            });
        }
        if hello.ticket.is_some() {
            // Tickets are for licensed servers, whose verifier is in `sixm-security`.
            return Err(AuthRefusal::UnverifiedTicket);
        }
        Err(AuthRefusal::MissingCredentials)
    }
}
