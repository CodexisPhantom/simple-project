//! A run against a server, at the pace of the clock on the wall.

use std::sync::Arc;
use std::time::Duration;

use sixm_net::record::RecordHandle;
use sixm_net::{Closed, ConnectionLike};
use sixm_proto::{ControlMessage, Welcome};
use sixm_telemetry::{Clock, SystemClock, VirtualClock};
use tokio::time::{Instant, sleep, sleep_until};

use crate::bot::Bot;
use crate::report::Jitter;
use crate::run::{Driver, Event, Messages};

/// Time for the goodbye to leave: nothing says when it did.
const CLOSE_FLUSH: Duration = Duration::from_millis(100);

/// When a session was there. It ends with the goodbye, and not when the connection got lost.
#[derive(Clone, Copy, Debug)]
pub struct Stay {
    pub session: u32,
    /// Before the first packet.
    pub from: Instant,
    pub until: Option<Instant>,
}

/// When a bot heard that a player joined or left.
#[derive(Clone, Copy, Debug)]
pub struct Sighting {
    pub session: u32,
    pub is_there: bool,
    pub at: Instant,
}

/// Waits for the network and for the next tick.
pub struct LiveDriver {
    /// Shows the last reading of the system clock. A replay repeats those and no others, so the
    /// bot must not see one that is not recorded.
    clock: Arc<VirtualClock>,
    recorder: Option<RecordHandle>,
    started: Instant,
    tick: Duration,
    stay: Duration,
    /// The next tick of the session.
    number: u32,
    /// When it began to connect.
    connecting: Instant,
    pub jitter: Jitter,
    pub stays: Vec<Stay>,
    pub sightings: Vec<Sighting>,
}

impl Default for LiveDriver {
    fn default() -> Self {
        let now = SystemClock.monotonic_us();
        Self {
            clock: Arc::new(VirtualClock::new(now.0, SystemClock.unix_ms())),
            recorder: None,
            started: Instant::now(),
            tick: Duration::ZERO,
            stay: Duration::ZERO,
            number: 0,
            connecting: Instant::now(),
            jitter: Jitter::default(),
            stays: Vec::new(),
            sightings: Vec::new(),
        }
    }
}

impl LiveDriver {
    /// Records the readings of the clock. `recorder` belongs to a recording that goes by the
    /// [`SystemClock`].
    pub fn record_into(&mut self, recorder: Option<RecordHandle>) {
        self.recorder = recorder;
    }

    fn read_clock(&self) {
        let now = match &self.recorder {
            Some(recorder) => recorder.sample_clock(),
            None => SystemClock.monotonic_us(),
        };
        self.clock.advance(now.0 - self.clock.monotonic_us().0);
    }

    fn note(&mut self, message: &ControlMessage) {
        let (session, is_there) = match *message {
            ControlMessage::PlayerJoined { session, .. } => (session, true),
            ControlMessage::PlayerLeft { session, .. } => (session, false),
            _ => return,
        };
        self.sightings.push(Sighting {
            session,
            is_there,
            at: Instant::now(),
        });
    }
}

impl Driver for LiveDriver {
    fn clock(&self) -> Arc<dyn Clock> {
        Arc::clone(&self.clock) as _
    }

    async fn handshake<F: Future>(&mut self, handshake: F) -> F::Output {
        self.connecting = Instant::now();
        let output = handshake.await;
        self.read_clock();
        output
    }

    fn begin(&mut self, welcome: &Welcome, stay: Duration) {
        self.tick = Duration::from_secs(1) / u32::from(welcome.tick_hz.max(1));
        self.stay = stay;
        (self.started, self.number) = (Instant::now(), 0);
        self.stays.push(Stay {
            session: welcome.session,
            from: self.connecting,
            until: None,
        });
    }

    async fn next<C: ConnectionLike>(&mut self, conn: &C, messages: &mut Messages) -> Event {
        // From the start, so that lateness never adds up.
        let due = self.started + self.tick * self.number;
        if due >= self.started + self.stay {
            if let Some(stay) = self.stays.last_mut() {
                stay.until = Some(Instant::now());
            }
            return Event::Leave;
        }
        loop {
            tokio::select! {
                // As in a frame of a client: first what arrived, then the tick. Otherwise a pause
                // of the machine looks like one of the network.
                biased;
                message = messages.next() => if let Some(message) = message {
                    self.read_clock();
                    self.note(&message);
                    return Event::Message(message);
                },
                Ok(datagram) = conn.recv_datagram() => {
                    self.read_clock();
                    return Event::Datagram(datagram);
                }
                closed = conn.closed() => return Event::Ended(match closed {
                    Closed::ByPeer { code, reason } => {
                        format!("the server closed the connection (code 0x{code:02X}): {reason}")
                    }
                    Closed::Locally => "closed here".to_owned(),
                    Closed::Lost(why) => why,
                }),
                () = sleep_until(due) => {
                    self.jitter.record(due.elapsed());
                    self.number += 1;
                    self.read_clock();
                    return Event::Tick;
                }
            }
        }
    }

    fn ticked(&mut self, bot: &Bot) {
        if let (Some(recorder), Some(tick)) = (&self.recorder, bot.ticked()) {
            recorder.set_tick(tick.0);
        }
    }

    async fn rest(&mut self, away: Duration) -> bool {
        sleep(away.max(CLOSE_FLUSH)).await;
        true
    }
}
