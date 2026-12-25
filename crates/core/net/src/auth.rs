//! Identity material carried by a `Hello`: the token verifier seam and the
//! verifier of a server without accounts.
//!
//! `sixm-net` cannot depend on `sixm-security`, so the verifier trait lives here
//! and the server supplies the verifier. [`DevAuth`] takes everybody at the name
//! they give; `sixm_security::admission` checks tickets too.

use sixm_proto::{Hello, MAX_NAME_BYTES};

/// Why the identity material of a `Hello` was refused (`0x13` auth reject).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuthRefusal {
    /// The `Hello` carried nothing that this server looks at.
    MissingCredentials,
    /// The name was empty.
    EmptyDevName,
    /// The name is longer than the other players can be told (`MAX_NAME_BYTES`).
    LongDevName,
    /// Only a name, and this server wants an account.
    AccountNeeded,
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
            Self::EmptyDevName => "empty name",
            Self::LongDevName => "name too long",
            Self::AccountNeeded => "no account, and this server wants one",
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
    /// The name a player without an account gave.
    pub name: Option<String>,
    /// Account id from a verified join ticket.
    pub account: Option<u128>,
}

/// Verifies the ticket or the name carried by a `Hello`.
pub trait TokenVerifier: Send + Sync {
    /// Checks the credential in `hello`.
    fn verify(&self, hello: &Hello) -> Result<VerifiedIdentity, AuthRefusal>;
}

/// Lets everybody in under the name they give, and looks at no ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DevAuth;

impl TokenVerifier for DevAuth {
    fn verify(&self, hello: &Hello) -> Result<VerifiedIdentity, AuthRefusal> {
        match &hello.dev_name {
            None => Err(AuthRefusal::MissingCredentials),
            Some(name) if name.is_empty() => Err(AuthRefusal::EmptyDevName),
            Some(name) if name.len() > MAX_NAME_BYTES => Err(AuthRefusal::LongDevName),
            Some(name) => Ok(VerifiedIdentity {
                name: Some(name.clone()),
                account: None,
            }),
        }
    }
}
