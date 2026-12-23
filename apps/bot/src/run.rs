//! One run: the sessions of a scenario, one after the other.
//!
//! What happens in a session is decided here, and what comes next by a [`Driver`]: the network and
//! the time of day, or a recording. All of it happens in one task, in the order in which it is
//! recorded, which is what makes a replay the same run.

use std::ffi::OsStr;
use std::future::pending;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use sixm_client_core::{ClientMetrics, LogInfo, PositionLogs};
use sixm_net::handshake::{JoinError, join};
use sixm_net::record::RecordError;
use sixm_net::{Closed, ConnectionLike, Datagram, NetError, StreamReader, Transport};
use sixm_proto::limits::MAX_CONTROL_FRAME;
use sixm_proto::{
    ControlMessage, Hello, MAX_DATAGRAM_PAYLOAD, PINNED_BITCODE_WIRE, Reject, Welcome, alpn,
    read_control,
};
use sixm_telemetry::Clock;
use sixm_telemetry::metrics::{Counter, Registry};
use thiserror::Error;
use tokio::time::timeout;

use crate::args::Options;
use crate::bot::Bot;
use crate::report::Report;
use crate::scenario::Script;
use crate::scenario::cheat::Cheat;

/// How long the server may take to answer the `Hello`.
const JOIN_LIMIT: Duration = Duration::from_secs(10);
/// How long a server that refused may take to close the connection.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// Why a run did not last as long as it should.
#[derive(Debug, Error)]
pub enum RunError {
    #[error("cannot connect: {0}")]
    Connect(#[from] NetError),
    #[error("not admitted: {0}")]
    Join(#[from] JoinError),
    #[error("refused with Reject 0x{code:02X}, {close}: {message}")]
    Refused {
        code: u16,
        close: String,
        message: String,
    },
    #[error("position log: {0}")]
    PositionLog(#[from] sixm_telemetry::Error),
    #[error("cannot record: {0}")]
    Record(#[from] RecordError),
    #[error("cannot write the files of the run: {0}")]
    File(#[from] std::io::Error),
    #[error("the session ended after {after_s:.1} s: {end}")]
    Ended { after_s: f64, end: String },
    #[error("the server let a flood go on")]
    FloodGoesOn,
}

/// What happens next in a session.
#[expect(
    clippy::large_enum_variant,
    reason = "there is one at a time, and most of them are datagrams"
)]
pub enum Event {
    /// It is time to simulate a tick.
    Tick,
    Message(ControlMessage),
    Datagram(Datagram),
    /// The time is over.
    Leave,
    /// The session ended too early, and why.
    Ended(String),
}

/// Decides what happens next, and what time it is.
pub trait Driver {
    /// The time the bot goes by. It stands still while something is handled.
    fn clock(&self) -> Arc<dyn Clock>;

    /// Runs the handshake from the connection on, and moves the clock to its end.
    async fn handshake<F: Future>(&mut self, handshake: F) -> F::Output;

    /// Begins the ticks of the session `welcome` is for.
    fn begin(&mut self, welcome: &Welcome, stay: Duration);

    /// Waits for what happens next, and moves the clock there.
    async fn next<C: ConnectionLike>(&mut self, conn: &C, messages: &mut Messages) -> Event;

    /// `bot` simulated a tick. What it sends comes after this.
    fn ticked(&mut self, bot: &Bot);

    /// Stays away after a session. `false` when that was the last one.
    async fn rest(&mut self, away: Duration) -> bool;
}

/// Plays `options` over `transport`, and counts in `registry` what is not in the report.
pub async fn run<T: Transport>(
    transport: &T,
    driver: &mut impl Driver,
    options: &Options,
    registry: &Registry,
) -> Result<Report, RunError> {
    let mut report = Report::default();
    let dropped = registry.counter("sixm_client_datagrams_dropped_total")?;
    let metrics = ClientMetrics::register(registry)?;
    let visits = options.scenario.visits(options.part, options.duration);
    for visit in visits {
        play(
            transport,
            driver,
            options,
            visit.stay,
            (dropped, metrics),
            &mut report,
        )
        .await?;
        if !driver.rest(visit.away).await {
            break;
        }
    }
    Ok(report)
}

/// Plays one session from the connection to the goodbye.
async fn play<T: Transport>(
    transport: &T,
    driver: &mut impl Driver,
    options: &Options,
    stay: Duration,
    (dropped, metrics): (Counter, ClientMetrics),
    report: &mut Report,
) -> Result<(), RunError> {
    let hello = hello(options);
    let handshake = async {
        let conn = transport.connect(options.server, alpn()).await?;
        let joined = join(&conn, &hello, JOIN_LIMIT).await;
        Ok::<_, NetError>((conn, joined))
    };
    let (conn, joined) = driver.handshake(handshake).await?;
    let joined = match joined {
        Err(JoinError::Rejected(reject)) => return Err(refused(&conn, reject).await),
        joined => joined?,
    };
    let welcome = joined.welcome;
    tracing::info!(session = welcome.session, name = options.name, "joined");
    let clock = driver.clock();
    let started = clock.monotonic_us();
    let info = LogInfo {
        welcome: &welcome,
        game_build: None,
        label: &options.name,
        start_unix_ms: clock.unix_ms(),
    };
    let number = report.visits.len() + 1;
    let file = |path: &Option<PathBuf>| path.as_deref().map(|path| of_visit(path, number));
    let (owner, observer) = (file(&options.position_log), file(&options.observer_log));
    let logs = PositionLogs::create(owner.as_deref(), observer.as_deref(), &info)?;
    let mut bot = Bot::new(
        &welcome,
        Script::new(options.scenario, options.part, welcome.session).loaded(
            options.part,
            options.seed,
            options.events,
        ),
        logs,
        Arc::clone(&clock),
        dropped,
    );
    bot.count_into(metrics);
    bot.counts = std::mem::take(&mut report.counts);

    // Its side of the stream stays open, or the server would end the session.
    let (reader, mut writer) = joined.stream.split();
    let mut messages = Messages::new(reader);
    driver.begin(&welcome, stay);
    let ended = loop {
        match driver.next(&conn, &mut messages).await {
            Event::Tick => {
                let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
                let update = bot.tick(&mut buffer);
                driver.ticked(&bot);
                if let Some(update) = update {
                    match conn.send_datagram(update) {
                        Ok(()) => {
                            bot.counts.datagrams_out += 1;
                            bot.counts.bytes_out += update.len() as u64;
                        }
                        Err(error) => tracing::debug!(%error, "datagram not sent"),
                    }
                    for datagram in bot.besides(update) {
                        // It is no loss when one does not go.
                        let _ = conn.send_datagram(datagram);
                    }
                }
                for message in bot.outbox.drain(..) {
                    if let Err(error) = writer.write_control(&message).await {
                        // What became of the connection is told by its end.
                        tracing::debug!(%error, ?message, "message not sent");
                    }
                }
            }
            Event::Message(message) => bot.hear(message),
            Event::Datagram(datagram) => bot.receive(datagram.as_slice()),
            Event::Leave => break None,
            Event::Ended(end) => break Some(end),
        }
    };
    conn.close_with(0, "bye");

    let lasted = clock.monotonic_us().0 - started.0;
    let lasted = Duration::from_micros(u64::try_from(lasted).unwrap_or(0));
    report.visited(welcome.session, lasted, bot.trail());
    let (counts, log) = bot.finish();
    report.counts = counts;
    let cheat = options.scenario.cheat(options.part);
    if cheat.is_some_and(Cheat::is_ended) {
        report.ended = ended;
    } else if let Some(end) = ended {
        let after_s = lasted.as_secs_f64();
        return Err(RunError::Ended { after_s, end });
    }
    Ok(log?)
}

/// The file of the session with this number: a position log holds one.
fn of_visit(path: &Path, number: usize) -> PathBuf {
    if number == 1 {
        return path.to_owned();
    }
    let part = |part: Option<&OsStr>| part.unwrap_or_default().display().to_string();
    let (stem, extension) = (part(path.file_stem()), part(path.extension()));
    path.with_file_name(format!("{stem}-{number}.{extension}"))
}

/// The server closes with the code of its `Reject` once that has arrived.
async fn refused<C: ConnectionLike>(conn: &C, reject: Reject) -> RunError {
    let close = match timeout(CLOSE_WAIT, conn.closed()).await {
        Ok(Closed::ByPeer { code, .. }) => format!("CONNECTION_CLOSE 0x{code:02X}"),
        _ => "no CONNECTION_CLOSE".to_owned(),
    };
    RunError::Refused {
        code: reject.code,
        close,
        message: reject.message,
    }
}

fn hello(options: &Options) -> Hello {
    Hello {
        protocol: options.protocol,
        bitcode: PINNED_BITCODE_WIRE,
        client_version: 0,
        // There is no game. A server that checks the build refuses a bot.
        game_build_timestamp: 0,
        game_build_hash: 0,
        dev_name: Some(options.name.clone()),
        ticket: None,
    }
}

type Reading = Pin<Box<dyn Future<Output = (StreamReader, Option<ControlMessage>)> + Send>>;

/// The messages of the control stream.
pub struct Messages {
    /// Reading a message cannot be cancelled, so it goes on from one call to the next.
    reading: Reading,
}

impl Messages {
    fn new(reader: StreamReader) -> Self {
        Self {
            reading: Box::pin(read(reader)),
        }
    }

    /// The next message, or `None` for one that cannot be read. Waits for ever once the stream has
    /// ended: what then happened to the connection is told by its end.
    ///
    /// Can be cancelled without losing anything.
    pub async fn next(&mut self) -> Option<ControlMessage> {
        let (reader, message) = (&mut self.reading).await;
        self.reading = Box::pin(read(reader));
        message
    }
}

async fn read(mut reader: StreamReader) -> (StreamReader, Option<ControlMessage>) {
    let mut frame = [0; MAX_CONTROL_FRAME];
    let Ok(len) = reader.read_frame(&mut frame).await else {
        return pending().await;
    };
    let message = read_control(&frame[..len]);
    let message = message.inspect_err(|error| tracing::error!(%error, "malformed control message"));
    (reader, message.ok())
}
