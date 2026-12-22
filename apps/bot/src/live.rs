//! A run against a server, at the pace of the clock on the wall.

use std::sync::Arc;
use std::time::Duration;

use sixm_net::record::RecordHandle;
use sixm_net::{Closed, ConnectionLike};
use sixm_telemetry::{Clock, SystemClock, VirtualClock};
use tokio::time::{Instant, sleep, sleep_until};

use crate::bot::Bot;
use crate::report::Jitter;
use crate::run::{Driver, Event, Messages};

/// Time for the goodbye to leave: nothing says when it did.
const CLOSE_FLUSH: Duration = Duration::from_millis(100);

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
    pub jitter: Jitter,
}

impl LiveDriver {
    /// `recorder` belongs to a recording that goes by the [`SystemClock`].
    pub fn new(recorder: Option<RecordHandle>) -> Self {
        let now = SystemClock.monotonic_us();
        Self {
            clock: Arc::new(VirtualClock::new(now.0, SystemClock.unix_ms())),
            recorder,
            started: Instant::now(),
            tick: Duration::ZERO,
            stay: Duration::ZERO,
            number: 0,
            jitter: Jitter::default(),
        }
    }

    fn read_clock(&self) {
        let now = match &self.recorder {
            Some(recorder) => recorder.sample_clock(),
            None => SystemClock.monotonic_us(),
        };
        self.clock.advance(now.0 - self.clock.monotonic_us().0);
    }
}

impl Driver for LiveDriver {
    fn clock(&self) -> Arc<dyn Clock> {
        Arc::clone(&self.clock) as _
    }

    async fn handshake<F: Future>(&mut self, handshake: F) -> F::Output {
        let output = handshake.await;
        self.read_clock();
        output
    }

    fn begin(&mut self, tick: Duration, stay: Duration) {
        (self.tick, self.stay) = (tick, stay);
        (self.started, self.number) = (Instant::now(), 0);
    }

    async fn next<C: ConnectionLike>(&mut self, conn: &C, messages: &mut Messages) -> Event {
        // From the start, so that lateness never adds up.
        let due = self.started + self.tick * self.number;
        if due >= self.started + self.stay {
            return Event::Leave;
        }
        loop {
            tokio::select! {
                // As in a frame of a client: first what arrived, then the tick. Otherwise a pause
                // of the machine looks like one of the network.
                biased;
                message = messages.next() => if let Some(message) = message {
                    self.read_clock();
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
