//! `--replay`: the run of a recording once more, without a network and without waiting.

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use std::{fs, io};

use sixm_net::ConnectionLike;
use sixm_net::record::{RecordError, RecordKind, Replay, Step};
use sixm_proto::Welcome;
use sixm_telemetry::metrics::Registry;
use sixm_telemetry::{Clock, VirtualClock};
use sixm_world::digest::DIGEST_PERIOD_TICKS;
use sixm_world::first_divergence;
use thiserror::Error;

use crate::args::Options;
use crate::bot::Bot;
use crate::capture::read_label;
use crate::report::{Replayed, Report};
use crate::run::{self, Driver, Event, Messages, RunError};

/// Why a recording could not be replayed to its end.
#[derive(Debug, Error)]
pub enum ReplayError {
    #[error(transparent)]
    Record(#[from] RecordError),
    #[error("not a recording of a bot: its label is `{0}`")]
    Label(String),
    #[error(transparent)]
    Run(#[from] RunError),
    #[error("digest {}: {error}", path.display())]
    Digest { path: PathBuf, error: io::Error },
}

impl ReplayError {
    /// The exit code of the process (observability.md §7.6).
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Record(error) => error.exit_code(),
            _ => 1,
        }
    }
}

/// Replays the recording at `path`, and writes the digest of what the bot knew next to it. One that
/// lacks something is refused, unless `allows_inexact`.
pub async fn replay(path: &Path, allows_inexact: bool) -> Result<Report, ReplayError> {
    let replay = if allows_inexact {
        Replay::open_inexact(path)?
    } else {
        Replay::open(path)?
    };
    let is_exact = replay.is_exact();
    if !is_exact {
        tracing::warn!("the recording is incomplete: the replay is inexact");
    }
    let label = &replay.header().label;
    let (scenario, part, name) =
        read_label(label).ok_or_else(|| ReplayError::Label(label.clone()))?;
    let options = Options {
        scenario,
        part,
        name: name.to_owned(),
        ..Options::default()
    };
    let transport = replay.transport();
    let mut driver = ReplayDriver::new(replay);
    let mut report = run::run(&transport, &mut driver, &options, &Registry::new()).await?;

    let digest = PathBuf::from(format!("{}.digest", path.display()));
    let before = fs::read_to_string(&digest).ok();
    fs::write(&digest, &driver.digest).map_err(|error| ReplayError::Digest {
        path: digest.clone(),
        error,
    })?;
    let changed = before.and_then(|before| {
        first_divergence(&before, &driver.digest).map(|divergence| divergence.to_string())
    });
    report.replay = Some(Replayed {
        outcome: driver.replay.finish(),
        digest,
        changed,
        is_exact,
    });
    Ok(report)
}

/// Repeats what a [`LiveDriver`](crate::live::LiveDriver) recorded.
struct ReplayDriver {
    replay: Replay,
    clock: Arc<VirtualClock>,
    connection: u32,
    /// The first step of the next connection.
    ahead: Option<Step>,
    /// A message or a datagram, until the reading of the clock that belongs to it.
    heard: Option<Event>,
    is_over: bool,
    ticks: u32,
    digest: String,
}

impl ReplayDriver {
    fn new(replay: Replay) -> Self {
        let start_ms = i64::try_from(replay.header().created_unix_ms).unwrap_or(0);
        Self {
            replay,
            clock: Arc::new(VirtualClock::new(0, start_ms)),
            connection: 0,
            ahead: None,
            heard: None,
            is_over: false,
            ticks: 0,
            digest: String::new(),
        }
    }

    /// Goes to the next step, whose time it then is. `None` at the end of the recording.
    fn step(&mut self) -> Option<Step> {
        let step = self.ahead.take().or_else(|| self.replay.step());
        match step {
            Some(step) => self.clock.advance(step.elapsed_us),
            None => self.is_over = true,
        }
        step
    }
}

impl Driver for ReplayDriver {
    fn clock(&self) -> Arc<dyn Clock> {
        Arc::clone(&self.clock) as _
    }

    async fn handshake<F: Future>(&mut self, handshake: F) -> F::Output {
        let release = async {
            while let Some(step) = self.step() {
                self.connection = step.connection;
                // The handshake reads what there is before it gets more.
                tokio::task::yield_now().await;
            }
            std::future::pending().await
        };
        let output = tokio::select! {
            biased;
            output = handshake => output,
            () = release => unreachable!("it never ends"),
        };
        // On to the reading of the clock at its end. What it answers to may be before that: the
        // first step of a connection is taken at the end of the one before.
        while let Some(step) = self.step() {
            self.connection = step.connection;
            if step.kind == RecordKind::Clock {
                break;
            }
        }
        output
    }

    fn begin(&mut self, _: &Welcome, _: Duration) {}

    async fn next<C: ConnectionLike>(&mut self, conn: &C, messages: &mut Messages) -> Event {
        loop {
            let Some(step) = self.replay.step() else {
                self.is_over = true;
                return Event::Leave;
            };
            if step.connection != self.connection {
                self.ahead = Some(step);
                return Event::Leave;
            }
            self.clock.advance(step.elapsed_us);
            match step.kind {
                RecordKind::StreamIn => {
                    self.heard = messages.next().await.map(Event::Message);
                }
                RecordKind::Clock => return self.heard.take().unwrap_or(Event::Tick),
                _ => match conn.recv_datagram().await {
                    Ok(datagram) => self.heard = Some(Event::Datagram(datagram)),
                    Err(error) => return Event::Ended(error.to_string()),
                },
            }
        }
    }

    fn ticked(&mut self, bot: &Bot) {
        self.ticks += 1;
        if self.ticks.is_multiple_of(DIGEST_PERIOD_TICKS) {
            // Writing to a `String` does not fail.
            let _ = writeln!(self.digest, "{}", bot.digest());
        }
    }

    async fn rest(&mut self, _: Duration) -> bool {
        !self.is_over
    }
}
