//! One stay on a server: from its address to the end of the connection.

use std::future::pending;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use sixm_net::handshake::Joined;
use sixm_net::identity::{Fingerprint, IdentityError, PinStore, PinnedServer, ServerAddress};
use sixm_net::{Closed, ConnectionLike, NetConfig, QuinnConnection, QuinnTransport, StreamReader};
use sixm_proto::limits::MAX_CONTROL_FRAME;
use sixm_proto::{ControlMessage, Hello, MAX_DATAGRAM_PAYLOAD, read_control};
use tokio::net::lookup_host;
use tokio::time::sleep;

use crate::connect::connect;
use crate::play::Joins;
use crate::queue::Outgoing;

/// How often to look whether the user has confirmed the key of a new server, or another ticket is there.
const POLL: Duration = Duration::from_millis(500);
/// Time for the goodbye to leave: nothing says when it did, and the thread of the network may end
/// right after.
const CLOSE_FLUSH: Duration = Duration::from_millis(100);

/// What happens on the way, for whoever shows it to the player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum News {
    /// On the way to the server.
    Connecting,
    /// The server admitted this client.
    Connected,
    /// There is no session. With a [`key`](Trouble::key) it goes on once the user has confirmed it, and
    /// after `ticket_expired` with the next ticket.
    Refused(Trouble),
    /// The session is over.
    Ended(Trouble),
}

/// Why there is no connection, or no longer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trouble {
    /// What the launcher knows it by.
    pub code: &'static str,
    /// What the player reads.
    pub message: String,
    /// The key of a server that nobody has confirmed yet.
    pub key: Option<Fingerprint>,
}

impl Trouble {
    fn new(code: &'static str, message: impl ToString) -> Self {
        Self {
            code,
            message: message.to_string(),
            key: None,
        }
    }
}

/// Joins `server` and stays until the connection ends. `pins` is the file with the servers the user
/// trusts ([`PinStore`]): the server must have the key that it names. For a server that is not in it
/// this waits until it is. `hello` gives the greeting for each attempt, and `None` as long as its
/// ticket is too old. The session is played through `joins`, on the thread that has its other side.
pub async fn visit(
    server: &ServerAddress,
    mut hello: impl FnMut() -> Option<Hello>,
    pins: &Path,
    joins: &Joins,
    mut tell: impl FnMut(News),
) {
    loop {
        let mut is_told = false;
        let hello = loop {
            if let Some(hello) = hello() {
                break hello;
            }
            if !is_told {
                is_told = true;
                let trouble =
                    Trouble::new("ticket_expired", "the ticket for the server is too old");
                tell(News::Refused(trouble));
            }
            sleep(POLL).await;
        };
        tell(News::Connecting);
        match join(server, &hello, pins).await {
            Ok((conn, joined)) => {
                tell(News::Connected);
                return tell(News::Ended(stay(&conn, joined, joins).await));
            }
            Err(trouble) => {
                let is_new = trouble.key.is_some();
                tell(News::Refused(trouble));
                if !is_new {
                    return;
                }
            }
        }
        while !read_pins(pins).is_ok_and(|store| store.get(server).is_some()) {
            sleep(POLL).await;
        }
    }
}

/// [`visit`] on this thread, which is then the thread of the network.
pub fn visit_blocking(
    server: &ServerAddress,
    hello: impl FnMut() -> Option<Hello>,
    pins: &Path,
    joins: &Joins,
    tell: impl FnMut(News),
) -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(visit(server, hello, pins, joins, tell));
    Ok(())
}

/// Tries the addresses of `server` until one of them answers.
async fn join(
    server: &ServerAddress,
    hello: &Hello,
    pins: &Path,
) -> Result<(QuinnConnection, Joined), Trouble> {
    let store = read_pins(pins).map_err(|error| Trouble::new("known-servers", error))?;
    let addresses = lookup_host((server.host(), server.port())).await;
    let addresses = addresses.map_err(|error| Trouble::new("unknown-host", error))?;
    let mut trouble = Trouble::new("unknown-host", "the name has no address");
    for address in addresses {
        let verifier = Arc::new(PinnedServer::new(&store, server.clone()));
        let transport = QuinnTransport::client(NetConfig::default(), verifier.clone())
            .map_err(|error| Trouble::new("no-answer", error))?;
        let error = match connect(&transport, address, hello, |_| {}).await {
            Ok(joined) => return Ok(joined),
            Err(error) => error,
        };
        if let Some(Err(identity)) = verifier.outcome() {
            return Err(not_trusted(&identity));
        }
        trouble = Trouble::new(error.code(), &error);
        if !error.is_retryable() {
            break;
        }
    }
    Err(trouble)
}

fn not_trusted(error: &IdentityError) -> Trouble {
    let (code, key) = match error {
        IdentityError::New { presented, .. } => ("new-server", Some(*presented)),
        IdentityError::Changed { .. } => ("changed-server", None),
        IdentityError::Malformed(_) => ("bad-certificate", None),
    };
    Trouble {
        key,
        ..Trouble::new(code, error)
    }
}

fn read_pins(file: &Path) -> io::Result<PinStore> {
    match std::fs::read_to_string(file) {
        Ok(text) => text
            .parse()
            .map_err(|error| io::Error::new(ErrorKind::InvalidData, error)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(PinStore::default()),
        Err(error) => Err(error),
    }
}

/// Carries the session between the connection and the thread of the game, until one of them ends
/// it.
async fn stay(conn: &QuinnConnection, joined: Joined, joins: &Joins) -> Trouble {
    let welcome = joined.welcome;
    // The server ends the session when this side of the stream closes.
    let (reader, mut writer) = joined.stream.split();
    let mut net = joins.join(welcome);
    // Reading a message cannot be cancelled, so it goes on from one round to the next.
    let reading = read(reader);
    tokio::pin!(reading);
    let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
    let trouble = loop {
        tokio::select! {
            // A message first: a datagram may name what it announces.
            biased;
            (reader, message) = &mut reading => {
                let Some(message) = message else {
                    break Trouble::new("connection-lost", "a message of the server cannot be read");
                };
                if !net.message(joins.clock().monotonic_us(), message) {
                    let why = "the game stood still too long for what the server sends";
                    break Trouble::new("connection-lost", why);
                }
                reading.set(read(reader));
            }
            Ok(datagram) = conn.recv_datagram() => {
                net.datagram(joins.clock().monotonic_us(), datagram.as_slice());
            }
            closed = conn.closed() => break over(closed),
            outgoing = net.next(&mut buffer) => match outgoing {
                Some(Outgoing::Update(len)) => {
                    if let Err(error) = conn.send_datagram(&buffer[..len]) {
                        tracing::debug!(%error, "datagram not sent");
                    }
                }
                Some(Outgoing::Message(message)) => {
                    // What became of the connection is told by its end.
                    if let Err(error) = writer.write_control(&message).await {
                        tracing::debug!(%error, ?message, "message not sent");
                    }
                }
                None => break Trouble::new("ended", "the game is over"),
            },
        }
        if net.is_lost() {
            let why = "the server did not take what the game sends";
            break Trouble::new("connection-lost", why);
        }
    };
    conn.close_with(0, "bye");
    sleep(CLOSE_FLUSH).await;
    trouble
}

/// The next message of the server, or `None` for one that cannot be read. Waits for ever once the
/// stream has ended: what then happened to the connection is told by its end.
async fn read(mut reader: StreamReader) -> (StreamReader, Option<ControlMessage>) {
    let mut frame = [0; MAX_CONTROL_FRAME];
    let Ok(len) = reader.read_frame(&mut frame).await else {
        return pending().await;
    };
    let message = read_control(&frame[..len]);
    let message = message.inspect_err(|error| tracing::error!(%error, "malformed control message"));
    (reader, message.ok())
}

fn over(closed: Closed) -> Trouble {
    match closed {
        Closed::ByPeer { reason, .. } => Trouble::new("ended", reason),
        Closed::Locally => Trouble::new("ended", "the client left"),
        Closed::Lost(reason) => Trouble::new("connection-lost", reason),
    }
}
