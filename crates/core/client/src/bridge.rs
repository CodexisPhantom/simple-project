//! A visit whose connection is in another program, for a game process that has no network of its own
//! (ADR-0042).
//!
//! [`serve`] is the side of that program: it runs the visit of [`crate::visit`], with a socket where
//! the frames of the game would be. [`visit`] is the side of the game: it feeds the same queues as a
//! visit of its own would. What has to be on the disk, the packages of the server, goes through the
//! cache that both see.
//!
//! A frame on the socket is its length (4 bytes, little endian) and one message in `bitcode`. The
//! side of the game takes no frame over [`MAX_FRAME`], and nothing that it would not take from a
//! server.

use std::ffi::OsString;
use std::fs::{self, File, TryLockError};
use std::future::pending;
use std::io::{self, ErrorKind};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bitcode::{Decode, DecodeOwned, Encode};
use sixm_net::QuinnConnection;
use sixm_net::identity::{Fingerprint, ServerAddress};
use sixm_proto::limits::MAX_CONTROL_BACKLOG;
use sixm_proto::{
    AdvertisedResource, ControlMessage, Hello, MAX_DATAGRAM_PAYLOAD, Welcome, encode_control,
    read_control, read_hello,
};
use sixm_resources::{ClientPackage, Config, Fetched};
use sixm_telemetry::{Clock, MonotonicUs, SystemClock};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{interval, sleep, timeout};

use crate::play::{Joins, packages};
use crate::queue::{NetEnd, Outgoing};
use crate::visit::{CODES, Net, News, POLL, Side, Trouble, WRITE_LIMIT, visit_through};

/// The longest frame: what says which files a package of thousands of them has.
const MAX_FRAME: usize = 1024 * 1024;
/// Datagrams that wait for the socket, in either direction. More are dropped.
const DATAGRAMS: usize = 64;
/// Pages of advertisements that wait, and packages that the game has yet to compile.
const PAGES: usize = 1024;
const PACKAGES: usize = 64;
/// Time for the goodbye to the server once the game is gone.
const GOODBYE: Duration = Duration::from_secs(1);
/// The longest message of a [`Trouble`] that the game takes.
const MAX_MESSAGE: usize = 1024;
/// The file that is locked while a helper runs, so that there is never a second one.
const LOCK: &str = "net-helper.lock";
/// Why a visit ends whose helper is not there any more.
const HELPER_GONE: &str = "the network helper of SixM ended";

/// From the game to its helper.
#[derive(Encode, Decode)]
enum ToHelper {
    /// The first frame: the server, the file with the servers the player trusts, the data folder and
    /// the greeting.
    Join {
        host: String,
        port: u16,
        pins: Vec<u8>,
        root: Vec<u8>,
        hello: Option<Vec<u8>>,
    },
    /// The greeting for the next attempt, `None` while the ticket is too old. Said again and again
    /// until the server has admitted the client.
    Hello(Option<Vec<u8>>),
    Update(Vec<u8>),
    Message(Vec<u8>),
    Advert(Vec<u8>),
}

/// From the helper to its game.
#[derive(Encode, Decode)]
enum ToGame {
    Connecting,
    Connected,
    Refused(WireTrouble),
    Ended(WireTrouble),
    Welcome(Vec<u8>),
    Datagram(Vec<u8>),
    Message(Vec<u8>),
    Package(Vec<u8>),
}

#[derive(Encode, Decode)]
struct WireTrouble {
    code: String,
    message: String,
    key: Option<String>,
}

impl From<Trouble> for WireTrouble {
    fn from(trouble: Trouble) -> Self {
        Self {
            code: trouble.code.to_owned(),
            message: trouble.message,
            key: trouble.key.map(|key| key.to_string()),
        }
    }
}

impl From<WireTrouble> for Trouble {
    fn from(wire: WireTrouble) -> Self {
        let code = CODES.into_iter().find(|it| *it == wire.code);
        let mut message = wire.message;
        message.truncate(message.floor_char_boundary(MAX_MESSAGE));
        Self {
            code: code.unwrap_or("not-connected"),
            message,
            key: wire.key.and_then(|key| key.parse().ok()),
        }
    }
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, what.to_owned())
}

/// The next frame. Not to be cancelled: what was read of a frame would be lost.
async fn read<T: DecodeOwned>(from: &mut OwnedReadHalf) -> io::Result<T> {
    let len = from.read_u32_le().await? as usize;
    if len > MAX_FRAME {
        return Err(invalid("a frame that is too long"));
    }
    let mut frame = vec![0; len];
    from.read_exact(&mut frame).await?;
    bitcode::decode(&frame).map_err(|_| invalid("a frame that cannot be read"))
}

/// Writes one frame. A reader that does not take it in time is given up, and after an error nothing
/// more is to be written.
async fn write(to: &mut OwnedWriteHalf, message: &impl Encode) -> io::Result<()> {
    let body = bitcode::encode(message);
    let len = u32::try_from(body.len()).ok();
    let len = len.filter(|&len| len as usize <= MAX_FRAME);
    let len = len.ok_or_else(|| invalid("a frame that is too long"))?;
    let frame = [&len.to_le_bytes()[..], &body].concat();
    timeout(WRITE_LIMIT, to.write_all(&frame)).await?
}

// The side of the helper.

/// Serves the one visit that the game at the other end of `socket` asks for, until it is over or the
/// game is gone, also when it was killed.
pub async fn serve(socket: UnixStream) -> io::Result<()> {
    let (mut from, mut to) = socket.into_split();
    let ToHelper::Join {
        host,
        port,
        pins,
        root,
        hello,
    } = read(&mut from).await?
    else {
        return Err(invalid("the first frame does not say where to go"));
    };
    let server = ServerAddress::new(&host, port).ok_or_else(|| invalid("no name of a server"))?;
    let pins = PathBuf::from(OsString::from_vec(pins));
    let root = PathBuf::from(OsString::from_vec(root));
    let _alone = match alone(&root).await {
        Ok(lock) => lock,
        Err(error) => {
            let why = format!("the network helper of SixM cannot start: {error}");
            let trouble = Trouble::new("not-connected", why);
            return write(&mut to, &ToGame::Refused(trouble.into())).await;
        }
    };

    let (out, outbound) = mpsc::channel(MAX_CONTROL_BACKLOG);
    let (datagrams, outbound_datagrams) = mpsc::channel(DATAGRAMS);
    let writing = tokio::spawn(write_all(to, outbound, outbound_datagrams));
    let (said, heard_said) = mpsc::channel(MAX_CONTROL_BACKLOG);
    let (updates, heard_updates) = mpsc::channel(DATAGRAMS);
    let (adverts, heard_adverts) = mpsc::channel(PAGES);
    let lost = Arc::new(AtomicBool::new(false));
    let greeting = Mutex::new(hello.and_then(|bytes| read_hello(&bytes).ok()));
    let relay = Relay {
        clock: Arc::new(SystemClock),
        root,
        out: out.clone(),
        datagrams,
        game: Mutex::new(Some(FromGame {
            said: heard_said,
            updates: heard_updates,
            adverts: heard_adverts,
            lost: Arc::clone(&lost),
        })),
    };
    let tell = |news| {
        let message = match news {
            News::Connecting => ToGame::Connecting,
            News::Connected => ToGame::Connected,
            News::Refused(trouble) => ToGame::Refused(trouble.into()),
            News::Ended(trouble) => ToGame::Ended(trouble.into()),
        };
        // A game that does not take this hears of the end of this program.
        let _ = out.try_send(message);
    };
    let latest = || {
        greeting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    };
    let game = ToRelay {
        greeting: &greeting,
        said,
        updates,
        adverts,
        lost,
    };
    tokio::select! {
        () = visit_through(&server, latest, &pins, &relay, tell) => {}
        () = async {
            game.hear(from).await;
            // The visit sees that the game is gone, and says goodbye to the server.
            sleep(GOODBYE).await;
        } => {}
    }
    // The writer ends once everything is written and nobody can say more.
    drop((relay, out));
    let _ = timeout(GOODBYE, writing).await;
    Ok(())
}

/// The lock of the one helper, as long as the file is kept. One of a game that has just ended is
/// still on its goodbye, and gets a moment.
async fn alone(root: &Path) -> io::Result<File> {
    fs::create_dir_all(root)?;
    let mut options = File::options();
    let file = options
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join(LOCK))?;
    for _ in 0..30 {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => sleep(Duration::from_millis(100)).await,
            Err(TryLockError::Error(error)) => return Err(error),
        }
    }
    Err(io::Error::new(
        ErrorKind::ResourceBusy,
        "another one is still running",
    ))
}

/// Writes what the helper has for its game, messages first.
async fn write_all(
    mut to: OwnedWriteHalf,
    mut messages: mpsc::Receiver<ToGame>,
    mut datagrams: mpsc::Receiver<Vec<u8>>,
) {
    loop {
        let message = tokio::select! {
            biased;
            message = messages.recv() => match message {
                Some(message) => message,
                None => return,
            },
            Some(datagram) = datagrams.recv() => ToGame::Datagram(datagram),
        };
        if let Err(error) = write(&mut to, &message).await {
            tracing::warn!(%error, "the game takes nothing more");
            return;
        }
    }
}

/// What the helper has read from its game.
struct FromGame {
    said: mpsc::Receiver<ControlMessage>,
    updates: mpsc::Receiver<Vec<u8>>,
    adverts: mpsc::Receiver<AdvertisedResource>,
    /// A message of the game did not fit.
    lost: Arc<AtomicBool>,
}

/// The other end of [`FromGame`].
struct ToRelay<'a> {
    greeting: &'a Mutex<Option<Hello>>,
    said: mpsc::Sender<ControlMessage>,
    updates: mpsc::Sender<Vec<u8>>,
    adverts: mpsc::Sender<AdvertisedResource>,
    lost: Arc<AtomicBool>,
}

impl ToRelay<'_> {
    /// Reads the game until it is gone, or says something that it cannot. Nothing here waits for the
    /// server, so the end of the game is seen at once.
    async fn hear(self, mut from: OwnedReadHalf) {
        while let Ok(message) = read::<ToHelper>(&mut from).await {
            match message {
                ToHelper::Hello(hello) => {
                    let hello = hello.and_then(|bytes| read_hello(&bytes).ok());
                    let mut greeting = self.greeting.lock().unwrap_or_else(PoisonError::into_inner);
                    *greeting = hello;
                }
                // Full queues drop datagrams.
                ToHelper::Update(update) if update.len() <= MAX_DATAGRAM_PAYLOAD => {
                    let _ = self.updates.try_send(update);
                }
                ToHelper::Message(bytes) => {
                    let Ok(message) = read_control(&bytes) else {
                        return;
                    };
                    if self.said.try_send(message).is_err() {
                        self.lost.store(true, Ordering::Relaxed);
                    }
                }
                ToHelper::Advert(bytes) => {
                    let Ok(ControlMessage::ResourceAdvertisement(page)) = read_control(&bytes)
                    else {
                        return;
                    };
                    if self.adverts.try_send(*page).is_err() {
                        self.lost.store(true, Ordering::Relaxed);
                    }
                }
                ToHelper::Update(_) | ToHelper::Join { .. } => return,
            }
        }
    }
}

/// The game of the helper: the socket.
struct Relay {
    clock: Arc<dyn Clock>,
    root: PathBuf,
    out: mpsc::Sender<ToGame>,
    datagrams: mpsc::Sender<Vec<u8>>,
    /// For the one session.
    game: Mutex<Option<FromGame>>,
}

impl Side for Relay {
    type Net = RelayNet;

    fn clock(&self) -> &dyn Clock {
        &*self.clock
    }

    fn join(
        &self,
        welcome: Welcome,
        key: Fingerprint,
        conn: &QuinnConnection,
    ) -> Result<(RelayNet, JoinHandle<()>), String> {
        let (session, cache) = packages(&self.root, &self.clock, welcome.session, key)?;
        let game = self
            .game
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let game = game.ok_or("a second session")?;
        let welcome = encode_control(&ControlMessage::Welcome(welcome));
        let welcome = welcome.map_err(|error| error.to_string())?;
        let _ = self.out.try_send(ToGame::Welcome(welcome));
        let (tell, told) = mpsc::channel(PAGES);
        let (ready, mut fetched) = mpsc::channel(PACKAGES);
        let (out, conn) = (self.out.clone(), conn.clone());
        let fetching = tokio::spawn(async move {
            let forward = async {
                while let Some(next) = fetched.recv().await {
                    let went = match next {
                        Fetched::Tell(message) => tell.send(message).await.is_ok(),
                        Fetched::Ready(package) => {
                            let package = ToGame::Package(package.handover());
                            out.send(package).await.is_ok()
                        }
                        Fetched::Failed(failure) => {
                            tracing::warn!(resource = failure.resource, "{failure}");
                            true
                        }
                    };
                    if !went {
                        break;
                    }
                }
            };
            let fetch = sixm_resources::fetch(conn, session, cache, game.adverts, ready);
            tokio::join!(fetch, forward);
        });
        let net = RelayNet {
            said: game.said,
            told,
            updates: game.updates,
            out: self.out.clone(),
            datagrams: self.datagrams.clone(),
            lost: game.lost,
        };
        Ok((net, fetching))
    }
}

struct RelayNet {
    said: mpsc::Receiver<ControlMessage>,
    /// What the transfers have for the server.
    told: mpsc::Receiver<ControlMessage>,
    updates: mpsc::Receiver<Vec<u8>>,
    out: mpsc::Sender<ToGame>,
    datagrams: mpsc::Sender<Vec<u8>>,
    lost: Arc<AtomicBool>,
}

impl Net for RelayNet {
    fn datagram(&mut self, _: MonotonicUs, datagram: &[u8]) {
        let _ = self.datagrams.try_send(datagram.to_vec());
    }

    fn message(&mut self, _: MonotonicUs, message: ControlMessage) -> bool {
        let message = encode_control(&message);
        message.is_ok_and(|bytes| self.out.try_send(ToGame::Message(bytes)).is_ok())
    }

    async fn next(&mut self, buffer: &mut [u8; MAX_DATAGRAM_PAYLOAD]) -> Option<Outgoing> {
        tokio::select! {
            biased;
            message = self.said.recv() => message.map(Outgoing::Message),
            Some(message) = self.told.recv() => Some(Outgoing::Message(message)),
            update = self.updates.recv() => update.map(|update| {
                buffer[..update.len()].copy_from_slice(&update);
                Outgoing::Update(update.len())
            }),
        }
    }

    fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }
}

// The side of the game.

/// A session of the helper, as the game has it.
struct Session {
    net: NetEnd,
    adverts: mpsc::Receiver<AdvertisedResource>,
    packages: mpsc::Sender<ClientPackage>,
}

enum FromSession {
    Out(Option<Outgoing>),
    Advert(Box<AdvertisedResource>),
}

/// [`crate::visit::visit`] through the helper at the other end of `socket`, which [`serve`]s it.
/// `root` is the data folder of SixM, as `joins` has it. When the helper ends before the visit does,
/// the news and what is returned say why.
pub async fn visit(
    socket: UnixStream,
    server: &ServerAddress,
    mut hello: impl FnMut() -> Option<Hello>,
    pins: &Path,
    root: &Path,
    joins: &Joins,
    mut tell: impl FnMut(News),
) -> Option<&'static str> {
    let (from, mut to) = socket.into_split();
    let (frames, mut heard) = mpsc::channel(DATAGRAMS);
    // Reading cannot be cancelled, so it has a task of its own.
    let reading = tokio::spawn(async move {
        let mut from = from;
        loop {
            match read::<ToGame>(&mut from).await {
                Ok(frame) => {
                    if frames.send(frame).await.is_err() {
                        return;
                    }
                }
                Err(error) => {
                    tracing::debug!(%error, "nothing more from the network helper");
                    return;
                }
            }
        }
    });
    let config = Config::for_root(root);
    let mut greet = move || hello().and_then(|hello| hello.encode().ok());
    let mut again = interval(POLL);
    let join = ToHelper::Join {
        host: server.host().to_owned(),
        port: server.port(),
        pins: pins.as_os_str().as_bytes().to_vec(),
        root: root.as_os_str().as_bytes().to_vec(),
        hello: greet(),
    };
    let mut is_connected = false;
    let mut session: Option<Session> = None;
    let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
    let ended = 'visit: {
        if write(&mut to, &join).await.is_err() {
            break 'visit Some(HELPER_GONE);
        }
        loop {
            let of_session = async {
                let Some(session) = &mut session else {
                    return pending().await;
                };
                tokio::select! {
                    out = session.net.next(&mut buffer) => FromSession::Out(out),
                    Some(page) = session.adverts.recv() => FromSession::Advert(page.into()),
                }
            };
            let answer = tokio::select! {
                biased;
                frame = heard.recv() => match frame {
                    None => break Some(HELPER_GONE),
                    Some(ToGame::Connecting) => {
                        tell(News::Connecting);
                        None
                    }
                    Some(ToGame::Connected) => {
                        is_connected = true;
                        tell(News::Connected);
                        None
                    }
                    Some(ToGame::Refused(trouble)) => {
                        let trouble = Trouble::from(trouble);
                        // With a key, or for a ticket, the helper goes on.
                        let goes_on = trouble.key.is_some() || trouble.code == "ticket_expired";
                        tell(News::Refused(trouble));
                        if !goes_on {
                            break None;
                        }
                        None
                    }
                    Some(ToGame::Ended(trouble)) => {
                        tell(News::Ended(trouble.into()));
                        break None;
                    }
                    Some(ToGame::Welcome(bytes)) => {
                        // Once per visit.
                        let (Ok(ControlMessage::Welcome(welcome)), None) =
                            (read_control(&bytes), &session)
                        else {
                            break Some("the network helper of SixM makes no sense");
                        };
                        let (net, transfers) = joins.join(welcome);
                        // A package waits here while the one before it is compiled.
                        let (packages, ready) = mpsc::channel(PAGES);
                        let adverts = transfers.relay(ready);
                        session = Some(Session { net, adverts, packages });
                        None
                    }
                    Some(ToGame::Datagram(datagram)) => {
                        if let Some(session) = &mut session {
                            let at = joins.clock().monotonic_us();
                            session.net.datagram(at, &datagram);
                        }
                        None
                    }
                    Some(ToGame::Message(bytes)) => {
                        let Ok(message) = read_control(&bytes) else {
                            break Some("a message of the server cannot be read");
                        };
                        let at = joins.clock().monotonic_us();
                        if let Some(session) = &mut session
                            && !session.net.message(at, message)
                        {
                            break Some("the game stood still too long for what the server sends");
                        }
                        None
                    }
                    Some(ToGame::Package(handover)) => {
                        match ClientPackage::take_over(&handover, &config) {
                            Ok(package) => {
                                if let Some(session) = &session
                                    && session.packages.try_send(package).is_err()
                                {
                                    break Some("the server sends more packages than the game takes");
                                }
                            }
                            Err(error) => tracing::warn!(%error, "a package is not taken"),
                        }
                        None
                    }
                },
                _ = again.tick(), if !is_connected => Some(ToHelper::Hello(greet())),
                from_session = of_session => match from_session {
                    FromSession::Out(Some(Outgoing::Update(len))) => {
                        Some(ToHelper::Update(buffer[..len].to_vec()))
                    }
                    FromSession::Out(Some(Outgoing::Message(message))) => {
                        encode_control(&message).ok().map(ToHelper::Message)
                    }
                    // The same end as of a visit of its own.
                    FromSession::Out(None) => {
                        tell(News::Ended(Trouble::new("ended", "the game is over")));
                        break None;
                    }
                    FromSession::Advert(page) => {
                        let page = ControlMessage::ResourceAdvertisement(page);
                        encode_control(&page).ok().map(ToHelper::Advert)
                    }
                },
            };
            if let Some(answer) = answer
                && write(&mut to, &answer).await.is_err()
            {
                break Some(HELPER_GONE);
            }
            if session.as_ref().is_some_and(|it| it.net.is_lost()) {
                break Some("the server did not take what the game sends");
            }
        }
    };
    reading.abort();
    if let Some(why) = ended {
        tell(if is_connected {
            News::Ended(Trouble::new("connection-lost", why))
        } else {
            News::Refused(Trouble::new("not-connected", why))
        });
    }
    ended
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream as StdUnixStream;
    use std::time::Instant;

    use super::*;

    async fn refusal(from: &mut OwnedReadHalf) -> Trouble {
        match read(from).await.expect("a frame") {
            ToGame::Refused(trouble) => trouble.into(),
            _ => panic!("no refusal"),
        }
    }

    #[tokio::test]
    async fn one_helper_at_a_time_and_none_without_a_game() {
        let root = std::env::temp_dir().join(format!("sixm-bridge-{}", std::process::id()));
        let start = async || {
            let (game, helper) = UnixStream::pair().expect("a pair");
            let serving = tokio::spawn(serve(helper));
            let (from, mut to) = game.into_split();
            // No greeting yet: the helper waits for one, and nothing goes on the network.
            let join = ToHelper::Join {
                host: "127.0.0.1".to_owned(),
                port: 9,
                pins: root.join("known").into_os_string().into_vec(),
                root: root.clone().into_os_string().into_vec(),
                hello: None,
            };
            write(&mut to, &join).await.expect("sent");
            (from, to, serving)
        };

        let (mut from, to, first) = start().await;
        assert_eq!(refusal(&mut from).await.code, "ticket_expired");
        let (mut second, _to, serving) = start().await;
        let why = refusal(&mut second).await;
        assert_eq!(why.code, "not-connected");
        assert!(why.message.contains("still running"), "{}", why.message);
        serving.await.expect("not a panic").expect("ends");

        drop((from, to));
        let ended = timeout(3 * GOODBYE, first).await;
        ended
            .expect("ends with its game")
            .expect("not a panic")
            .expect("ends");
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn a_frame_that_is_too_long_or_makes_no_sense_is_refused() {
        let too_long = u32::try_from(MAX_FRAME + 1).expect("small").to_le_bytes();
        let garbage = [4, 0, 0, 0, 0xff, 0xff, 0xff, 0xff];
        for bytes in [&too_long[..], &garbage] {
            let (mut game, helper) = UnixStream::pair().expect("a pair");
            game.write_all(bytes).await.expect("sent");
            let (mut from, _to) = helper.into_split();
            let error = read::<ToGame>(&mut from).await.err().expect("refused");
            assert_eq!(error.kind(), ErrorKind::InvalidData, "{error}");
        }
    }

    /// What the socket between the game and its helper adds to a message: half of a round trip
    /// between two threads, each with a runtime of its own, as the two programs have them.
    #[tokio::test]
    #[ignore = "a measurement: cargo test --release -p sixm-client-core hop -- --ignored --nocapture"]
    async fn hop() {
        let (game, helper) = StdUnixStream::pair().expect("a pair");
        let echo = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime");
            runtime.block_on(async {
                helper.set_nonblocking(true).expect("a socket");
                let helper = UnixStream::from_std(helper).expect("a socket");
                let (mut from, mut to) = helper.into_split();
                while let Ok(ToHelper::Update(update)) = read(&mut from).await {
                    write(&mut to, &ToGame::Datagram(update))
                        .await
                        .expect("sent");
                }
            });
        });
        game.set_nonblocking(true).expect("a socket");
        let (mut from, mut to) = UnixStream::from_std(game).expect("a socket").into_split();
        let update = ToHelper::Update(vec![7; MAX_DATAGRAM_PAYLOAD]);
        let mut trips = Vec::new();
        for _ in 0..3000 {
            // Both sleep between two messages, as between two frames.
            sleep(Duration::from_millis(5)).await;
            let began = Instant::now();
            write(&mut to, &update).await.expect("sent");
            read::<ToGame>(&mut from).await.expect("back");
            trips.push(began.elapsed() / 2);
        }
        trips.sort_unstable();
        let at = |part: usize| trips[trips.len() * part / 100];
        println!(
            "one hop of {MAX_DATAGRAM_PAYLOAD} bytes: p50 {:?}, p99 {:?}, max {:?}",
            at(50),
            at(99),
            trips[trips.len() - 1]
        );
        drop((from, to));
        echo.join().expect("not a panic");
    }
}
