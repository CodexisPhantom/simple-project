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
use sixm_proto::{ControlMessage, Hello, MAX_DATAGRAM_PAYLOAD, Welcome, read_control};
use sixm_telemetry::{Clock, MonotonicUs};
use tokio::net::lookup_host;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

use crate::connect::connect;
use crate::play::Joins;
use crate::queue::{NetEnd, Outgoing};

/// How often to look whether the user has confirmed the key of a new server, or another ticket is there.
pub(crate) const POLL: Duration = Duration::from_millis(500);
/// Time for the goodbye to leave: nothing says when it did, and the thread of the network may end
/// right after.
const CLOSE_FLUSH: Duration = Duration::from_millis(100);
/// How long a message may take to leave. While one waits, nothing else of the session goes on, its
/// end included: a server that reads no more would hold it for good.
pub(crate) const WRITE_LIMIT: Duration = Duration::from_secs(5);
/// Why a session ends whose server does not keep up.
const NOT_TAKEN: &str = "the server did not take what the game sends";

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

/// Every code there is. What another program says is one of them, see `bridge`.
#[cfg(unix)]
pub(crate) const CODES: [&str; 16] = [
    "bad-certificate",
    "banned",
    "build-mismatch",
    "changed-server",
    "connection-lost",
    "ended",
    "known-servers",
    "new-server",
    "no-answer",
    "not-authenticated",
    "not-connected",
    "protocol-mismatch",
    "refused",
    "server-full",
    "ticket_expired",
    "unknown-host",
];

impl Trouble {
    pub(crate) fn new(code: &'static str, message: impl ToString) -> Self {
        Self {
            code,
            message: message.to_string(),
            key: None,
        }
    }
}

/// What a visit plays through: the frames of the game, in this program ([`Joins`]) or behind a
/// socket ([`bridge`](crate::bridge)).
pub(crate) trait Side {
    type Net: Net;

    fn clock(&self) -> &dyn Clock;

    /// Tells the game of a session on the server with the key `key`, and starts getting its
    /// packages over `conn`. The session lasts until what this returns is dropped. The error says
    /// what the player has to look after.
    fn join(
        &self,
        welcome: Welcome,
        key: Fingerprint,
        conn: &QuinnConnection,
    ) -> Result<(Self::Net, JoinHandle<()>), String>;
}

/// The end of one session that the network has: see [`NetEnd`], whose functions these are.
pub(crate) trait Net {
    fn datagram(&mut self, at: MonotonicUs, datagram: &[u8]);
    #[must_use]
    fn message(&mut self, at: MonotonicUs, message: ControlMessage) -> bool;
    async fn next(&mut self, buffer: &mut [u8; MAX_DATAGRAM_PAYLOAD]) -> Option<Outgoing>;
    fn is_lost(&self) -> bool;
}

impl Net for NetEnd {
    fn datagram(&mut self, at: MonotonicUs, datagram: &[u8]) {
        NetEnd::datagram(self, at, datagram);
    }

    fn message(&mut self, at: MonotonicUs, message: ControlMessage) -> bool {
        NetEnd::message(self, at, message)
    }

    async fn next(&mut self, buffer: &mut [u8; MAX_DATAGRAM_PAYLOAD]) -> Option<Outgoing> {
        NetEnd::next(self, buffer).await
    }

    fn is_lost(&self) -> bool {
        NetEnd::is_lost(self)
    }
}

/// Joins `server` and stays until the connection ends. `pins` is the file with the servers the user
/// trusts ([`PinStore`]): the server must have the key that it names. For a server that is not in it
/// this waits until it is. `hello` gives the greeting for each attempt, and `None` as long as its
/// ticket is too old. The session is played through `joins`, on the thread that has its other side.
pub async fn visit(
    server: &ServerAddress,
    hello: impl FnMut() -> Option<Hello>,
    pins: &Path,
    joins: &Joins,
    tell: impl FnMut(News),
) {
    visit_through(server, hello, pins, joins, tell).await;
}

/// [`visit`], whatever has the frames of the game.
pub(crate) async fn visit_through(
    server: &ServerAddress,
    mut hello: impl FnMut() -> Option<Hello>,
    pins: &Path,
    side: &impl Side,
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
            Ok((conn, joined, key)) => {
                tell(News::Connected);
                return tell(News::Ended(stay(&conn, joined, key, side).await));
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
) -> Result<(QuinnConnection, Joined, Fingerprint), Trouble> {
    let store = read_pins(pins).map_err(|error| Trouble::new("known-servers", error))?;
    let addresses = lookup_host((server.host(), server.port())).await;
    let addresses = addresses.map_err(|error| Trouble::new("unknown-host", error))?;
    let mut trouble = Trouble::new("unknown-host", "the name has no address");
    for address in addresses {
        let verifier = Arc::new(PinnedServer::new(&store, server.clone()));
        let transport = QuinnTransport::client(NetConfig::default(), verifier.clone())
            .map_err(|error| Trouble::new("no-answer", error))?;
        let error = match connect(&transport, address, hello, |_| {}).await {
            Ok((conn, joined)) => {
                // The server showed the key of its pin, or there would be no connection.
                let key = store.get(server).map(|pin| pin.fingerprint);
                let key = key.ok_or_else(|| Trouble::new("known-servers", "no pin"))?;
                return Ok((conn, joined, key));
            }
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
async fn stay(
    conn: &QuinnConnection,
    joined: Joined,
    key: Fingerprint,
    side: &impl Side,
) -> Trouble {
    let (mut net, fetching) = match side.join(joined.welcome, key, conn) {
        Ok(session) => session,
        Err(why) => {
            conn.close_with(0, "bye");
            sleep(CLOSE_FLUSH).await;
            return Trouble::new("known-servers", why);
        }
    };
    // The server ends the session when this side of the stream closes.
    let (reader, mut writer) = joined.stream.split();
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
                if !net.message(side.clock().monotonic_us(), message) {
                    let why = "the game stood still too long for what the server sends";
                    break Trouble::new("connection-lost", why);
                }
                reading.set(read(reader));
            }
            Ok(datagram) = conn.recv_datagram() => {
                net.datagram(side.clock().monotonic_us(), datagram.as_slice());
            }
            closed = conn.closed() => break over(closed),
            outgoing = net.next(&mut buffer) => match outgoing {
                Some(Outgoing::Update(len)) => {
                    if let Err(error) = conn.send_datagram(&buffer[..len]) {
                        tracing::debug!(%error, "datagram not sent");
                    }
                }
                Some(Outgoing::Message(message)) => {
                    match timeout(WRITE_LIMIT, writer.write_control(&message)).await {
                        Ok(Ok(())) => {}
                        // What became of the connection is told by its end.
                        Ok(Err(error)) => tracing::debug!(%error, ?message, "message not sent"),
                        // Cut off in the middle: nothing is written after it.
                        Err(_) => break Trouble::new("connection-lost", NOT_TAKEN),
                    }
                }
                None => break Trouble::new("ended", "the game is over"),
            },
        }
        if net.is_lost() {
            break Trouble::new("connection-lost", NOT_TAKEN);
        }
    };
    fetching.abort();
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

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use sixm_common::Tick;
    use sixm_game_api::fake::FakeGame;
    use sixm_game_api::{ModelKey, Vec3};
    use sixm_net::auth::{DevAuth, VerifiedIdentity};
    use sixm_net::handshake::{ServerSettings, accept};
    use sixm_net::{
        AdmissionPolicy, Listener, Rejection, ServerIdentity, SessionRegistry, Transport,
    };
    use sixm_proto::{PINNED_BITCODE_WIRE, PROTOCOL};
    use sixm_telemetry::SystemClock;
    use sixm_telemetry::metrics::Registry;

    use super::*;
    use crate::frame::Link;
    use crate::play::play;

    struct OpenDoor;

    impl AdmissionPolicy for OpenDoor {
        fn capacity(&self) -> Option<usize> {
            Some(1)
        }

        fn admit(&self, _: &VerifiedIdentity, _: usize) -> Result<(), Rejection> {
            Ok(())
        }
    }

    /// Admits the client, and from then on reads nothing of what it says.
    async fn serve_and_never_read(mut listener: Listener<QuinnConnection>) {
        let registry = Mutex::new(SessionRegistry::new(
            NetConfig::default(),
            Box::new(DevAuth),
            Box::new(OpenDoor),
            Arc::new(SystemClock),
        ));
        let conn = listener.accept().await.expect("a client");
        let settings = ServerSettings::default();
        let _accepted = accept(&conn, &registry, &settings, || Tick(1)).await;
        pending().await
    }

    #[tokio::test]
    async fn a_server_that_reads_no_more_ends_the_session() {
        let certificate =
            rcgen::generate_simple_self_signed(vec!["sixm".to_owned()]).expect("a certificate");
        let der = certificate.cert.der().to_vec();
        let key = Fingerprint::of_certificate(&der).expect("a key");
        let identity = ServerIdentity::from_der(der, certificate.signing_key.serialize_der());
        let listener = QuinnTransport::server(NetConfig::default(), identity)
            .expect("a server")
            .listen("127.0.0.1:0".parse().expect("loopback"))
            .await
            .expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let server = ServerAddress::new("127.0.0.1", port).expect("a host");
        let name = format!("sixm-unread-{}.txt", std::process::id());
        let pins = std::env::temp_dir().join(name);
        let mut store = PinStore::default();
        store.pin(server.clone(), key, 0).expect("a new pin");
        std::fs::write(&pins, store.to_string()).expect("the pins");

        let clock = Arc::new(SystemClock);
        let at = Vec3::default();
        let shown = Arc::new(FakeGame::new(Arc::clone(&clock) as _, ModelKey(0), at));
        let root = std::env::temp_dir().join(format!("sixm-unread-{}", std::process::id()));
        let (joins, game) =
            play(clock, &Registry::new(), shown, Vec::new(), root.clone()).expect("new metrics");
        let hello = Hello {
            protocol: PROTOCOL,
            bitcode: PINNED_BITCODE_WIRE,
            client_version: 0,
            game_build_timestamp: 7,
            game_build_hash: 8,
            dev_name: Some("ann".to_owned()),
            ticket: None,
        };
        let mut told = Vec::new();
        let next = || Some(hello.clone());
        let visit = visit(&server, next, &pins, &joins, |news| told.push(news));
        // A game that goes on sending, more than a server takes without reading.
        let sending = async {
            let mut link = loop {
                if let Ok((_, link, _)) = game.joined.try_recv() {
                    break link;
                }
                sleep(Duration::from_millis(10)).await;
            };
            while !link.is_over() {
                for _ in 0..16 {
                    link.send_message(ControlMessage::NetEvent {
                        resource: 0,
                        event: 0,
                        payload: vec![0; 1000],
                    });
                }
                sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::select! {
            () = serve_and_never_read(listener) => {}
            _ = timeout(WRITE_LIMIT * 3, async { tokio::join!(visit, sending) }) => {}
        }
        let Some(News::Ended(end)) = told.last() else {
            panic!("{told:?}");
        };
        assert_eq!(
            (end.code, end.message.as_str()),
            ("connection-lost", NOT_TAKEN)
        );
        let _ = std::fs::remove_file(&pins);
        let _ = std::fs::remove_dir_all(&root);
    }
}
