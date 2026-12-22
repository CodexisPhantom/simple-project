//! One run: connects, joins, pumps ticks until the time is over, leaves.

use std::sync::Arc;
use std::time::Duration;

use sixm_net::handshake::{JoinError, join};
use sixm_net::{Closed, ConnectionLike, NetError, StreamReader, Transport};
use sixm_proto::limits::MAX_CONTROL_FRAME;
use sixm_proto::{
    ControlMessage, Hello, MAX_DATAGRAM_PAYLOAD, PINNED_BITCODE_WIRE, PROTOCOL, alpn, read_control,
};
use sixm_telemetry::Clock;
use thiserror::Error;
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until};

use crate::args::Options;
use crate::bot::Bot;
use crate::report::{Jitter, PositionLog, Report};

/// How long the server may take to answer the `Hello`.
const JOIN_LIMIT: Duration = Duration::from_secs(10);
/// Control messages that may wait to be handled. The stream waits beyond that.
const MESSAGES: usize = 256;
/// Time for the goodbye to leave: nothing says when it did.
const CLOSE_FLUSH: Duration = Duration::from_millis(100);

/// Why a run did not last as long as it should.
#[derive(Debug, Error)]
pub enum RunError {
    #[error("cannot connect: {0}")]
    Connect(#[from] NetError),
    #[error("not admitted: {0}")]
    Join(#[from] JoinError),
    #[error("position log: {0}")]
    PositionLog(#[from] sixm_telemetry::Error),
    #[error("the session ended after {after_s:.1} s: {end}")]
    Ended { after_s: f64, end: String },
}

/// Plays `options` over `transport`.
pub async fn run<T: Transport>(
    transport: &T,
    options: &Options,
    clock: Arc<dyn Clock>,
) -> Result<Report, RunError> {
    let conn = transport.connect(options.server, alpn()).await?;
    let hello = Hello {
        protocol: PROTOCOL,
        bitcode: PINNED_BITCODE_WIRE,
        client_version: 0,
        // There is no game. A server that checks the build refuses a bot.
        game_build_timestamp: 0,
        game_build_hash: 0,
        dev_name: Some(options.name.clone()),
        ticket: None,
    };
    let joined = join(&conn, &hello, JOIN_LIMIT).await?;
    let welcome = joined.welcome;
    tracing::info!(session = welcome.session, name = options.name, "joined");
    let log = options.position_log.as_deref();
    let log = log
        .map(|path| PositionLog::create(path, &options.name, &welcome, clock.unix_ms()))
        .transpose()?;
    let mut bot = Bot::new(&welcome, options.scenario, log, clock);

    // A bot asks for nothing. Its side of the stream stays open, or the server would end the session.
    let (reader, _writer) = joined.stream.split();
    let (sender, messages) = mpsc::channel(MESSAGES);
    tokio::spawn(read_messages(reader, sender));

    let started = Instant::now();
    let tick = Duration::from_secs(1) / u32::from(welcome.tick_hz.max(1));
    let played = play(&conn, &mut bot, messages, tick, options.duration).await;
    let lasted = started.elapsed();
    conn.close_with(0, "bye");
    tokio::time::sleep(CLOSE_FLUSH).await;

    let (counts, log) = bot.finish();
    let jitter = played.map_err(|end| RunError::Ended {
        after_s: lasted.as_secs_f64(),
        end,
    })?;
    log?;
    Ok(Report {
        session: welcome.session,
        lasted,
        counts,
        jitter,
    })
}

/// Pumps ticks for `duration`, or says why the session ended before.
async fn play<C: ConnectionLike>(
    conn: &C,
    bot: &mut Bot,
    mut messages: mpsc::Receiver<ControlMessage>,
    tick: Duration,
    duration: Duration,
) -> Result<Jitter, String> {
    let started = Instant::now();
    let mut jitter = Jitter::default();
    let mut number = 0;
    loop {
        // From the start, so that lateness never adds up.
        let due = started + tick * number;
        if due >= started + duration {
            return Ok(jitter);
        }
        tokio::select! {
            () = sleep_until(due) => {
                jitter.record(due.elapsed());
                number += 1;
                let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
                if let Some(update) = bot.tick(&mut buffer) {
                    match conn.send_datagram(update) {
                        Ok(()) => {
                            bot.counts.datagrams_out += 1;
                            bot.counts.bytes_out += update.len() as u64;
                        }
                        Err(error) => tracing::debug!(%error, "datagram not sent"),
                    }
                }
            }
            Some(message) = messages.recv() => bot.hear(message),
            Ok(datagram) = conn.recv_datagram() => bot.receive(datagram.as_slice()),
            closed = conn.closed() => return Err(match closed {
                Closed::ByPeer { code, reason } => {
                    format!("the server closed the connection (code 0x{code:02X}): {reason}")
                }
                Closed::Locally => "closed here".to_owned(),
                Closed::Lost(why) => why,
            }),
        }
    }
}

/// Reads the control stream until it ends. What then happened to the connection is told by its end.
async fn read_messages(mut reader: StreamReader, messages: mpsc::Sender<ControlMessage>) {
    let mut frame = [0; MAX_CONTROL_FRAME];
    while let Ok(len) = reader.read_frame(&mut frame).await {
        match read_control(&frame[..len]) {
            Ok(message) => {
                if messages.send(message).await.is_err() {
                    return;
                }
            }
            Err(error) => tracing::error!(%error, "malformed control message"),
        }
    }
}
