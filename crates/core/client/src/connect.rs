//! From an address to a session the server admitted, or to the reason why not (networking.md §4
//! flows).

use std::net::SocketAddr;
use std::time::Duration;

use sixm_net::handshake::{JoinError, Joined, join};
use sixm_net::{NetError, Transport};
use sixm_proto::{Hello, Reject, RejectCode, alpn};
use thiserror::Error;

/// How long the server may take to answer the `Hello`.
const JOIN_LIMIT: Duration = Duration::from_secs(10);

/// How far a connection got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectState {
    /// On the way to the server.
    Connecting,
    /// Connected. The server decides about the `Hello`.
    Joining,
    /// Admitted: the session runs.
    Joined,
    /// It ended without a session.
    Failed,
}

/// Why there is no session. Of a refusal, the `Display` is the message of the server, which is
/// written for the player.
#[derive(Debug, Error)]
pub enum ConnectError {
    /// The server speaks another protocol: one of the two needs an update.
    #[error("{}", .0.message)]
    ProtocolMismatch(Reject),
    /// The server is full.
    #[error("{}", .0.message)]
    Full(Reject),
    /// The server wants another build of the game.
    #[error("{}", .0.message)]
    BuildMismatch(Reject),
    /// The server does not accept the name or the ticket.
    #[error("{}", .0.message)]
    NotAuthenticated(Reject),
    /// The player is banned.
    #[error("{}", .0.message)]
    Banned(Reject),
    /// Refused for a reason this client is too old to know.
    #[error("{}", .0.message)]
    Refused(Reject),
    /// There was no answer that says yes or no.
    #[error(transparent)]
    NoAnswer(JoinError),
}

impl ConnectError {
    /// Whether another attempt can go better. Neither a version nor a ban changes by trying again.
    pub fn is_retryable(&self) -> bool {
        matches!(self, Self::NoAnswer(_))
    }

    /// What the launcher knows it by.
    pub fn code(&self) -> &'static str {
        match self {
            Self::ProtocolMismatch(_) => "protocol-mismatch",
            Self::Full(_) => "server-full",
            Self::BuildMismatch(_) => "build-mismatch",
            Self::NotAuthenticated(_) => "not-authenticated",
            Self::Banned(_) => "banned",
            Self::Refused(_) => "refused",
            Self::NoAnswer(_) => "no-answer",
        }
    }
}

impl From<JoinError> for ConnectError {
    fn from(error: JoinError) -> Self {
        let JoinError::Rejected(reject) = error else {
            return Self::NoAnswer(error);
        };
        match RejectCode::from_wire(reject.code) {
            Some(RejectCode::Protocol) => Self::ProtocolMismatch(reject),
            Some(RejectCode::Capacity) => Self::Full(reject),
            Some(RejectCode::Build) => Self::BuildMismatch(reject),
            Some(RejectCode::Auth) => Self::NotAuthenticated(reject),
            Some(RejectCode::Banned) => Self::Banned(reject),
            None => Self::Refused(reject),
        }
    }
}

impl From<NetError> for ConnectError {
    fn from(error: NetError) -> Self {
        Self::NoAnswer(error.into())
    }
}

/// Connects to `server` and joins it. `on_state` hears of each step, and is not to block.
pub async fn connect<T: Transport>(
    transport: &T,
    server: SocketAddr,
    hello: &Hello,
    mut on_state: impl FnMut(ConnectState),
) -> Result<(T::Conn, Joined), ConnectError> {
    let attempt = async {
        on_state(ConnectState::Connecting);
        let conn = transport.connect(server, alpn()).await?;
        on_state(ConnectState::Joining);
        let joined = join(&conn, hello, JOIN_LIMIT).await?;
        Ok((conn, joined))
    };
    let result = attempt.await;
    on_state(match &result {
        Ok(_) => ConnectState::Joined,
        Err(_) => ConnectState::Failed,
    });
    if let Err(error) = &result {
        // Of another protocol, the message names both versions.
        tracing::warn!(%server, %error, "not joined");
    }
    result
}
