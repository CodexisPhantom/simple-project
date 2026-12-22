//! The client's side of the handshake.

use std::time::Duration;

use sixm_proto::limits::MAX_CONTROL_FRAME;
use sixm_proto::{ControlMessage, Hello, Reject, Welcome, read_control};
use thiserror::Error;
use tokio::time::timeout;

use crate::error::NetError;
use crate::stream::Stream;
use crate::transport::{Closed, ConnectionLike};

/// How long a failed read waits for the connection to say why it closed.
const CLOSE_REASON_WAIT: Duration = Duration::from_millis(500);

/// A client the server admitted.
pub struct Joined {
    /// The server's parameters. The client runs on these, never on defaults of its own.
    pub welcome: Welcome,
    /// Stream 0, still open.
    pub stream: Stream,
}

/// Why a server could not be joined.
#[derive(Debug, Error)]
pub enum JoinError {
    /// The server refused and said why; the message is meant for the player. Retrying is useless
    /// until something changes on either side.
    #[error("{}", .0.message)]
    Rejected(Reject),
    /// The server closed the connection without an answer.
    #[error("the server closed the connection (code 0x{code:02X}): {reason}")]
    Closed {
        /// The code of its `CONNECTION_CLOSE`.
        code: u64,
        /// The reason sent with it.
        reason: String,
    },
    /// The server did not answer in time.
    #[error("the server did not answer in time")]
    Timeout,
    /// The server answered with something other than `Welcome` or `Reject`.
    #[error("the server broke the handshake protocol")]
    UnexpectedMessage,
    /// The `Hello` could not be encoded or the answer could not be decoded, or the network failed.
    #[error(transparent)]
    Net(#[from] NetError),
}

impl From<sixm_proto::Error> for JoinError {
    fn from(error: sixm_proto::Error) -> Self {
        Self::Net(error.into())
    }
}

/// Sends `hello` on a fresh connection and waits up to `limit` for the server's answer.
pub async fn join<C: ConnectionLike>(
    conn: &C,
    hello: &Hello,
    limit: Duration,
) -> Result<Joined, JoinError> {
    let bytes = hello.encode()?;
    let exchange = async {
        let mut stream = conn.open_stream().await?;
        stream.write_frame(&bytes).await?;
        let mut frame = [0u8; MAX_CONTROL_FRAME];
        let len = stream.read_frame(&mut frame).await?;
        Ok::<_, NetError>((stream, read_control(&frame[..len])?))
    };
    let (stream, answer) = match timeout(limit, exchange).await {
        Ok(Ok(answered)) => answered,
        Ok(Err(error)) => return Err(closed_or(conn, error).await),
        Err(_) => return Err(JoinError::Timeout),
    };
    match answer {
        ControlMessage::Welcome(welcome) => Ok(Joined { welcome, stream }),
        ControlMessage::Reject(reject) => Err(JoinError::Rejected(reject)),
        _ => Err(JoinError::UnexpectedMessage),
    }
}

/// Prefers the server's close code over the stream error it caused.
async fn closed_or<C: ConnectionLike>(conn: &C, error: NetError) -> JoinError {
    match timeout(CLOSE_REASON_WAIT, conn.closed()).await {
        Ok(Closed::ByPeer { code, reason }) => JoinError::Closed { code, reason },
        _ => JoinError::Net(error),
    }
}
