//! The server's side of the handshake.

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use sixm_common::Tick;
use sixm_common::logging::utc_minute;
use sixm_proto::version::ProtocolVersion;
use sixm_proto::{
    ControlMessage, HELLO_MAX_BYTES, Hello, PINNED_BITCODE_WIRE, PROTOCOL, Reject, Welcome,
    read_hello_versions,
};
use thiserror::Error;
use tokio::time::{Instant, timeout, timeout_at};

use super::{CLOSE_HANDSHAKE_TIMEOUT, CLOSE_RATE_LIMITED, check_hello};
use crate::error::NetError;
use crate::session::{Admission, BuildId, ConnectionRefusal, Rejection, SessionRegistry};
use crate::stream::Stream;
use crate::transport::ConnectionLike;

/// How long a refused peer may take to acknowledge its `Reject` before it is closed regardless.
const REJECT_FLUSH: Duration = Duration::from_secs(1);

/// What the server tells every client in `Welcome`, and the build it expects from them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerSettings {
    /// The game build clients must run; `None` when the server does not know its own.
    pub build: Option<BuildId>,
    /// Simulation tick rate.
    pub tick_hz: u16,
    /// Snapshot rate.
    pub snapshot_hz: u16,
    /// Remote peds in a client's interest set.
    pub n_ped: u16,
    /// Remote vehicles in a client's interest set.
    pub n_vehicle: u16,
    /// Interpolation delay clients apply.
    pub interp_delay_ms: u16,
    /// Routing bucket new players start in.
    pub routing_bucket: u16,
}

impl Default for ServerSettings {
    /// The initial values of networking.md §3 (`SyncConfig`).
    fn default() -> Self {
        Self {
            build: None,
            tick_hz: 30,
            snapshot_hz: 20,
            n_ped: 64,
            n_vehicle: 16,
            interp_delay_ms: 100,
            routing_bucket: 0,
        }
    }
}

/// An admitted peer.
pub struct Accepted {
    /// The session and the identity behind it.
    pub admission: Admission,
    /// Stream 0, still open.
    pub stream: Stream,
}

/// Why a connection did not become a session. The connection is closed in every case.
#[derive(Debug, Error)]
pub enum HandshakeError {
    /// The source IP opened too many connections this minute.
    #[error("too many connections from this address, retry in {retry_after_us} us")]
    RateLimited {
        /// Microseconds until the address may connect again.
        retry_after_us: i64,
    },
    /// No complete `Hello` arrived in time.
    #[error("no complete hello before the handshake timeout")]
    Timeout,
    /// A gate refused the peer, which was told why.
    #[error("{}", .0.message)]
    Rejected(Reject),
    /// The connection failed.
    #[error(transparent)]
    Net(#[from] NetError),
}

/// Takes a fresh connection through every gate, and answers `Welcome` or `Reject`.
///
/// `now` is asked for the server tick at admission. The registry is only locked for the decisions
/// themselves, never across a read or a write. Nothing but the half-open stub and one fixed buffer
/// exists for the peer before it is admitted.
pub async fn accept<C: ConnectionLike>(
    conn: &C,
    registry: &Mutex<SessionRegistry>,
    settings: &ServerSettings,
    now: impl Fn() -> Tick + Send,
) -> Result<Accepted, HandshakeError> {
    // Held until this function returns, whichever way it does.
    let half_open = conn.take_half_open();
    let (rate, config) = {
        let mut registry = lock(registry);
        let rate = registry.check_join_rate(conn.remote_address().ip());
        (rate, registry.config().clone())
    };
    if let Err(ConnectionRefusal::RateLimited { retry_after_us }) = rate {
        conn.close_with(CLOSE_RATE_LIMITED, "too many connections");
        return Err(HandshakeError::RateLimited { retry_after_us });
    }

    let deadline = half_open.as_ref().map_or_else(
        || Instant::now() + config.handshake_timeout,
        |stub| Instant::from_std(stub.deadline()),
    );
    let mut buffer = [0u8; HELLO_MAX_BYTES];
    let Ok(read) = timeout_at(deadline, read_hello(conn, &mut buffer)).await else {
        conn.close_with(CLOSE_HANDSHAKE_TIMEOUT, "handshake timeout");
        return Err(HandshakeError::Timeout);
    };
    let (mut stream, frame) = read?;

    let build = settings.build.filter(|_| config.require_same_build);
    let hello = frame.map(|len| &buffer[..len]);
    let versions = hello
        .as_ref()
        .ok()
        .and_then(|bytes| read_hello_versions(bytes).ok());
    let verdict = hello
        .and_then(|bytes| check_hello(bytes, build, Hello::decode))
        .and_then(|hello| {
            let mut registry = lock(registry);
            let tick = now();
            let mut admission = registry.try_admit(&hello, conn.remote_address())?;
            registry.touch(admission.session.id, tick);
            admission.session.last_seen_tick = tick;
            Ok((admission, tick))
        });
    let (admission, tick) = match verdict {
        Ok(admitted) => admitted,
        Err(rejection) => {
            let limit = lock(registry).capacity();
            let reject = reject_message(&rejection, versions, limit);
            refuse(conn, stream, &reject, versions).await;
            return Err(HandshakeError::Rejected(reject));
        }
    };

    let session = admission.session.id;
    let welcome = ControlMessage::Welcome(Welcome {
        session: session.0,
        server_tick: tick.0,
        tick_hz: settings.tick_hz,
        snapshot_hz: settings.snapshot_hz,
        n_ped: settings.n_ped,
        n_vehicle: settings.n_vehicle,
        interp_delay_ms: settings.interp_delay_ms,
        datagram_cap: u16::try_from(conn.max_datagram_payload()).unwrap_or(u16::MAX),
        routing_bucket: settings.routing_bucket,
    });
    if let Err(error) = stream.write_control(&welcome).await {
        // The peer left between its `Hello` and our answer: give the slot back.
        lock(registry).remove(session);
        return Err(error.into());
    }
    tracing::info!(
        session = session.0,
        peer = %conn.remote_address(),
        player = admission.session.player.0,
        "client admitted"
    );
    Ok(Accepted { admission, stream })
}

fn lock(registry: &Mutex<SessionRegistry>) -> MutexGuard<'_, SessionRegistry> {
    registry
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Reads the `Hello` frame. A frame over the cap is a refusal, decided on its length alone.
async fn read_hello<C: ConnectionLike>(
    conn: &C,
    buffer: &mut [u8; HELLO_MAX_BYTES],
) -> Result<(Stream, Result<usize, Rejection>), NetError> {
    let mut stream = conn.accept_stream().await?;
    let frame = match stream.read_frame(buffer).await {
        Ok(len) => Ok(len),
        Err(NetError::BufferTooSmall { needed: len, .. } | NetError::FrameTooLarge { len, .. }) => {
            Err(Rejection::Malformed(sixm_proto::Error::HelloTooLarge {
                len,
                max: HELLO_MAX_BYTES,
            }))
        }
        Err(error) => return Err(error),
    };
    Ok((stream, frame))
}

fn reject_message(
    rejection: &Rejection,
    versions: Option<(ProtocolVersion, u16)>,
    capacity: Option<usize>,
) -> Reject {
    let limit = match rejection {
        Rejection::Capacity { limit } => *limit,
        // 0 reads as "none".
        _ => capacity.map_or(0, |limit| u16::try_from(limit).unwrap_or(u16::MAX)),
    };
    let (client, client_bitcode) = versions.unwrap_or((PROTOCOL, PINNED_BITCODE_WIRE));
    let mut reject = Reject::new(
        rejection.reject_code(),
        PROTOCOL,
        PINNED_BITCODE_WIRE,
        limit,
        client,
        client_bitcode,
    );
    match rejection {
        // The versions agree or could not be read, so the mismatch sentence would mislead.
        Rejection::Malformed(error) => {
            reject.message = format!("SixM handshake refused: malformed hello ({error}).");
        }
        Rejection::Banned { reason, expires_at } => {
            let until = match expires_at {
                0 => String::new(),
                &end => format!(" until {}", utc_minute(end)),
            };
            reject.message = format!("You are banned from this server{until}. Reason: {reason}");
        }
        _ => {}
    }
    reject
}

/// Sends the `Reject`, waits for the peer to have it, then closes with the same code.
async fn refuse<C: ConnectionLike>(
    conn: &C,
    mut stream: Stream,
    reject: &Reject,
    versions: Option<(ProtocolVersion, u16)>,
) {
    tracing::warn!(
        // No session exists for a refused peer; real ids start at 1.
        session = 0,
        peer = %conn.remote_address(),
        server_protocol = %PROTOCOL,
        client_protocol = %versions.map_or_else(|| "unknown".to_owned(), |(own, _)| own.to_string()),
        code = reject.code,
        "{}",
        reject.message
    );
    let message = ControlMessage::Reject(reject.clone());
    let delivery = async {
        stream.write_control(&message).await?;
        stream.finish().await
    };
    match timeout(REJECT_FLUSH, delivery).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::debug!(%error, "reject not delivered"),
        Err(_) => tracing::debug!("reject not acknowledged in time"),
    }
    conn.close_with(u32::from(reject.code), "rejected");
}
