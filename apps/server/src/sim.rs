//! The simulation thread: the fixed 30 Hz tick, and what it measures.
//!
//! Nothing here is async (D16). The network tasks reach it through the queues
//! of `sixm-net` and read the current tick from [`SimHandle`].

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use sixm_common::logging::Throttle;
use sixm_common::{SessionId, Tick};
use sixm_net::queue::{Consumer, Producer, PushError, queue};
use sixm_net::record::RecordHandle;
use sixm_proto::ControlMessage;
use sixm_sync::Environment;
use sixm_telemetry::metrics::{Counter, Gauge, Histogram, PER_TICK_BOUNDS_US, Registry, names};
use sixm_telemetry::{Clock, SystemClock};
use sixm_world::{World, WorldTick};
use tokio::sync::oneshot;

/// Name of the simulation thread.
pub const THREAD_NAME: &str = "sixm-sim";
/// Ticks per second (D15).
pub const TICK_HZ: u16 = 30;
/// CPU time one tick may take (B5).
const TICK_BUDGET_US: i64 = 16_600;
/// Ticks the loop runs back to back to catch up; a longer stall is skipped.
const MAX_BACKLOG: i64 = TICK_HZ as i64;
/// Players that may wait for the next tick to start.
const JOIN_QUEUE: usize = 64;
/// Control messages one client may have waiting to be written.
const CONTROL_QUEUE: usize = 64;
/// The routing bucket of every player, until scripts can move them (M6).
const BUCKET: u16 = 0;

/// A client that finished its handshake, and the way to its control stream.
struct Client {
    session: SessionId,
    control: Producer<ControlMessage>,
}

/// The simulation's rows of the metric table (observability.md §5.3).
#[derive(Clone, Copy)]
pub struct SimMetrics {
    tick_us: Histogram,
    overruns: Counter,
    rate_hz: Gauge,
    players: Gauge,
    entities: Gauge,
    queue_depth: Gauge,
    dropped: Counter,
}

impl SimMetrics {
    /// Registers them; a second call on one registry is an error.
    pub fn register(registry: &Registry) -> sixm_telemetry::Result<Self> {
        Ok(Self {
            tick_us: registry.histogram(names::SERVER_TICK_US, PER_TICK_BOUNDS_US)?,
            overruns: registry.counter(names::SERVER_TICK_OVERRUNS_TOTAL)?,
            rate_hz: registry.gauge(names::SERVER_TICK_RATE_HZ)?,
            players: registry.gauge(names::SERVER_PLAYERS)?,
            entities: registry.gauge(names::SERVER_ENTITIES)?,
            queue_depth: registry.gauge(names::SERVER_NET_QUEUE_DEPTH)?,
            dropped: registry.counter(names::SERVER_DATAGRAMS_DROPPED_TOTAL)?,
        })
    }
}

/// Time as the tick loop sees it, so that a test can run hours in a moment.
trait Pacer {
    fn now_us(&self) -> i64;
    fn sleep_us(&self, us: u64);
}

impl Pacer for SystemClock {
    fn now_us(&self) -> i64 {
        self.monotonic_us().0
    }

    fn sleep_us(&self, us: u64) {
        thread::sleep(Duration::from_micros(us));
    }
}

/// The world and everything one tick touches.
struct Simulation {
    world: WorldTick,
    environment: Environment,
    /// Environment messages of this tick, by bucket.
    announcements: Vec<(u16, ControlMessage)>,
    clients: Vec<Client>,
    joins: Consumer<Client>,
    tick: Arc<AtomicU32>,
    recorder: Option<RecordHandle>,
    metrics: SimMetrics,
}

impl Simulation {
    /// Runs one tick.
    ///
    /// # Panics
    /// Anywhere but on the simulation thread: world state has one owner, and a
    /// tick inside an async task would stall the sockets.
    fn step(&mut self, tick: Tick) {
        assert_eq!(
            thread::current().name(),
            Some(THREAD_NAME),
            "a tick must run on the simulation thread"
        );
        self.tick.store(tick.0, Ordering::Relaxed);
        if let Some(recorder) = &self.recorder {
            recorder.set_tick(tick.0);
        }
        self.metrics
            .queue_depth
            .set(i64::try_from(self.joins.len()).unwrap_or(i64::MAX));
        for client in self.joins.drain() {
            // Its queue is empty, or its connection ended already: the next one finds out.
            client.control.push(self.environment.enter(BUCKET, tick));
            self.clients.push(client);
        }

        // Client updates arrive with their validation (M4-004): an unchecked one
        // must not reach the world.
        self.world.advance(tick, std::iter::empty());

        self.environment.tick(tick, &mut self.announcements);
        for (_, message) in self.announcements.drain(..) {
            for client in &self.clients {
                client.control.push(message.clone());
            }
        }

        self.clients.retain(|client| {
            // Spread over the second by session, so that ticks stay even.
            let due = tick.0.wrapping_add(client.session.0) % u32::from(TICK_HZ) == 0;
            // The queue closes when the connection ends: the client is then gone.
            !due || client.control.push(ControlMessage::TimeSync {
                server_tick: tick.0,
                // No client tick is known before the first state update (M4-004).
                client_tick: 0,
            })
        });
        self.metrics.players.set(self.clients.len() as i64);
        self.metrics
            .entities
            .set(self.world.world().live_count() as i64);
    }

    /// Runs `step` 30 times per second until `stop` is set.
    ///
    /// Tick `n` is due at `n / 30` s after the start, whatever the earlier ones
    /// took, so lateness never adds up.
    fn run(
        &mut self,
        pacer: &impl Pacer,
        stop: &AtomicBool,
        mut step: impl FnMut(&mut Self, Tick),
    ) {
        let hz = i64::from(TICK_HZ);
        let overrun_log = Throttle::new(Duration::from_secs(1));
        let started = pacer.now_us();
        let mut second_started = started;
        let mut number: i64 = 0;
        let mut ran: i64 = 0;
        while !stop.load(Ordering::Relaxed) {
            let due = started + number * 1_000_000 / hz;
            if let Ok(wait @ 1..) = u64::try_from(due - pacer.now_us()) {
                pacer.sleep_us(wait);
            }

            let begun = pacer.now_us();
            // The tick counter wraps after 4.5 years, as networking.md §4 says.
            step(self, Tick(number as u32));
            let ended = pacer.now_us();

            let took = ended - begun;
            self.metrics.tick_us.record(took.unsigned_abs());
            if took > TICK_BUDGET_US {
                self.metrics.overruns.add(1);
                if overrun_log.allow() {
                    tracing::warn!(tick = number, took_us = took, "tick over budget");
                }
            }
            number += 1;
            // Ticks that ran, not tick numbers: some may have been skipped.
            ran += 1;
            if ran == hz {
                let elapsed = (begun - second_started).max(1);
                self.metrics
                    .rate_hz
                    .set((ran * 1_000_000 + elapsed / 2) / elapsed);
                second_started = begun;
                ran = 0;
            }
            let now = (ended - started) * hz / 1_000_000;
            if now - number > MAX_BACKLOG {
                tracing::warn!(skipped = now - number, "simulation stalled, ticks skipped");
                number = now;
            }
        }
    }
}

/// What the network tasks hold of the simulation.
#[derive(Clone)]
pub struct SimHandle {
    joins: Producer<Client>,
    tick: Arc<AtomicU32>,
    dropped: Counter,
}

impl SimHandle {
    /// The tick being simulated.
    pub fn tick(&self) -> Tick {
        Tick(self.tick.load(Ordering::Relaxed))
    }

    /// Hands a new client over and returns what the simulation will tell it.
    /// Dropping that end is how the simulation learns that the client left.
    pub async fn join(&self, session: SessionId) -> Consumer<ControlMessage> {
        let (control, messages) = queue(CONTROL_QUEUE, self.dropped);
        let mut client = Client { session, control };
        // A join must not be lost. The queue is empty again after one tick.
        while let Err(PushError::Full(back)) = self.joins.try_push(client) {
            client = back;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        messages
    }
}

/// The running simulation thread. Dropping it stops the thread.
pub struct SimThread {
    handle: SimHandle,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl SimThread {
    /// Starts the thread on `world`, under the sky of `environment`. The receiver resolves when the
    /// thread ends, which before [`SimThread`] is dropped means that it failed.
    pub fn spawn(
        world: World,
        environment: Environment,
        metrics: SimMetrics,
        recorder: Option<RecordHandle>,
    ) -> std::io::Result<(Self, oneshot::Receiver<()>)> {
        let (joins, new_clients) = queue(JOIN_QUEUE, metrics.dropped);
        let handle = SimHandle {
            joins,
            tick: Arc::new(AtomicU32::new(0)),
            dropped: metrics.dropped,
        };
        let mut simulation = Simulation {
            world: WorldTick::new(world),
            environment,
            announcements: Vec::with_capacity(1),
            clients: Vec::new(),
            joins: new_clients,
            tick: Arc::clone(&handle.tick),
            recorder,
            metrics,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let (alive, ended) = oneshot::channel::<()>();
        let thread = thread::Builder::new()
            .name(THREAD_NAME.to_owned())
            .spawn(move || {
                // Dropped on return and on panic alike.
                let _alive = alive;
                simulation.run(&SystemClock, &stopped, Simulation::step);
            })?;
        let sim = Self {
            handle,
            stop,
            thread: Some(thread),
        };
        Ok((sim, ended))
    }

    /// The side the network tasks hold.
    pub fn handle(&self) -> SimHandle {
        self.handle.clone()
    }
}

impl Drop for SimThread {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            tracing::error!("the simulation thread panicked");
        }
    }
}

#[cfg(test)]
#[path = "sim/tests.rs"]
mod tests;
