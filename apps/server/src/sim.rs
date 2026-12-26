//! The simulation thread: the fixed 30 Hz tick, and what it measures.
//!
//! Nothing here is async (D16). The network tasks reach it through bounded queues
//! and read the current tick from [`SimHandle`].

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use sixm_common::logging::Throttle;
use sixm_common::{ClientId, EntityId, SessionId, Tick};
use sixm_net::record::RecordHandle;
use sixm_proto::{BagScope, ControlMessage, LeaveReason, encode_control};
use sixm_resources::Offer;
use sixm_scripting::{Outgoing, Received};
use sixm_security::Principal;
use sixm_sync::{Environment, Players, simulator};
use sixm_telemetry::metrics::{
    BYTES_PER_S_BOUNDS, Counter, Gauge, Histogram, Registry, SERVER_TICK_BOUNDS_US, names,
};
use sixm_telemetry::{Clock, SystemClock};
use sixm_world::{World, WorldTick};
use tokio::sync::{mpsc, oneshot, watch};

use crate::link::{ClientLink, Ending, NetLink, link};
use crate::resources::Resources;

mod steps;

use steps::{Step, StepCosts};

/// Name of the simulation thread.
pub const THREAD_NAME: &str = "sixm-sim";
/// Ticks per second (D15).
pub const TICK_HZ: u16 = 30;
/// CPU time one tick may take (B5).
const TICK_BUDGET_US: i64 = 16_600;
/// Ticks the loop runs back to back to catch up; a longer stall is skipped.
const MAX_BACKLOG: i64 = TICK_HZ as i64;
/// Joins that may wait in the queue. Those behind them wait for room, first come first served.
const JOIN_QUEUE: usize = 64;
/// Players let in per tick, 240 a second. Everybody there is told of each, so that many at once
/// would stop the tick; the others wait for the next one.
const JOINS_PER_TICK: usize = 8;

/// What a server simulates.
pub struct Game {
    /// The world, with what is in it before anyone joins.
    pub world: World,
    pub environment: Environment,
    pub players: Players,
    pub resources: Resources,
}

/// The simulation's rows of the metric table (observability.md §5.3).
#[derive(Clone, Copy)]
pub struct SimMetrics {
    tick_us: Histogram,
    scripts_us: Histogram,
    overruns: Counter,
    rate_hz: Gauge,
    players: Gauge,
    entities: Gauge,
    queue_depth: Gauge,
    dropped: Counter,
    event_rejects: Counter,
    state_rejects: Counter,
    commands_denied: Counter,
    bucket_moves: Counter,
    client_bytes: Gauge,
    client_tx: Histogram,
    rx_bytes: Gauge,
    tx_bytes: Gauge,
    records_dropped: Counter,
    snapshots_skipped: Counter,
    steps: StepCosts,
}

impl SimMetrics {
    /// Registers them; a second call on one registry is an error.
    pub fn register(registry: &Registry) -> sixm_telemetry::Result<Self> {
        Ok(Self {
            tick_us: registry.histogram(names::SERVER_TICK_US, SERVER_TICK_BOUNDS_US)?,
            scripts_us: registry
                .histogram(names::SERVER_SCRIPT_CPU_US_PER_TICK, SERVER_TICK_BOUNDS_US)?,
            overruns: registry.counter(names::SERVER_TICK_OVERRUNS_TOTAL)?,
            rate_hz: registry.gauge(names::SERVER_TICK_RATE_HZ)?,
            players: registry.gauge(names::SERVER_PLAYERS)?,
            entities: registry.gauge(names::SERVER_ENTITIES)?,
            queue_depth: registry.gauge(names::SERVER_NET_QUEUE_DEPTH)?,
            dropped: registry.counter(names::SERVER_DATAGRAMS_DROPPED_TOTAL)?,
            event_rejects: registry.counter(names::SERVER_EVENT_REJECTS_TOTAL)?,
            state_rejects: registry.counter(names::SERVER_STATE_REJECTS_TOTAL)?,
            commands_denied: registry.counter(names::SERVER_COMMANDS_DENIED_TOTAL)?,
            bucket_moves: registry.counter(names::SERVER_BUCKET_MOVES_TOTAL)?,
            client_bytes: registry.gauge(names::SERVER_CLIENT_BUDGET_BYTES_PER_S)?,
            client_tx: registry
                .histogram(names::SERVER_CLIENT_TX_BYTES_PER_S, BYTES_PER_S_BOUNDS)?,
            rx_bytes: registry.gauge(names::SERVER_NET_RX_BYTES_PER_S)?,
            tx_bytes: registry.gauge(names::SERVER_NET_TX_BYTES_PER_S)?,
            records_dropped: registry.counter(names::SERVER_SNAPSHOT_RECORDS_DROPPED_TOTAL)?,
            snapshots_skipped: registry.counter(names::SERVER_SNAPSHOTS_SKIPPED_TOTAL)?,
            steps: StepCosts::register(registry)?,
        })
    }

    /// Counts in `rejects` what a client sent for scripts and they do not get, and says whether it
    /// ends the session.
    fn scripts(rejects: Counter, received: Received) -> Option<Ending> {
        match received {
            Received::Delivered | Received::Dropped => None,
            Received::Declined | Received::Refused(_) => {
                rejects.add(1);
                None
            }
            Received::Disconnect(violation) => {
                rejects.add(1);
                Some(Ending::Events(violation))
            }
        }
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
    players: Players,
    resources: Resources,
    /// Environment messages of this tick, by bucket.
    announcements: Vec<(u16, ControlMessage)>,
    clients: Vec<(ClientId, ClientLink)>,
    places: Places,
    /// Who left in this tick, kept for its room.
    leaving: Vec<(ClientId, LeaveReason)>,
    joins: mpsc::Receiver<ClientLink>,
    tick: Arc<AtomicU32>,
    recorder: Option<RecordHandle>,
    metrics: SimMetrics,
    /// Bytes of datagrams taken since the bandwidth was last written down.
    received: u64,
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
        let mut steps = self.metrics.steps.begin();
        self.tick.store(tick.0, Ordering::Relaxed);
        if let Some(recorder) = &self.recorder {
            recorder.set_tick(tick.0);
        }
        self.metrics
            .queue_depth
            .set(i64::try_from(self.joins.len()).unwrap_or(i64::MAX));
        // Moves the clock of the world. What the clients say goes through `players`, which checks
        // it: nothing unchecked may be queued here.
        self.world.advance(tick, std::iter::empty());
        self.receive(tick);
        steps.end(Step::Receive);
        // First out, then in: a player may be back within one tick.
        self.part(tick);
        self.admit(tick);
        steps.end(Step::Sessions);
        // Before the snapshots, which take what the scripts did with them.
        let cpu = self.with_world(Resources::tick);
        let cpu_us = u64::try_from(cpu.as_micros()).unwrap_or(u64::MAX);
        self.metrics.scripts_us.record(cpu_us);
        let denied = self.resources.take_refused_commands();
        self.metrics.commands_denied.add(denied.into());
        self.change_buckets(tick);
        steps.end(Step::Scripts);

        let world = self.world.world_mut();
        self.players.pass_ownership(world, tick);
        steps.end(Step::Ownership);
        self.players.select_interest(world, tick);
        steps.end(Step::Interest);
        // What a join had no room for goes first.
        for (_, link) in &mut self.clients {
            link.flush();
        }
        for notice in self.players.notices() {
            if let Some(at) = self.places.of_client(notice.client) {
                let link = &mut self.clients[at].1;
                self.resources.told_client(link.session, &notice.message);
                link.tell(notice.message);
            }
        }
        self.resources.sweep_state(|entity| world.is_live(entity));
        // Before the events of the scripts: whoever handles one reads the value it goes with.
        for convar in self.resources.take_convars() {
            tell_all(&mut self.clients, &convar);
        }
        // After the entities they may be about.
        for Outgoing { to, message } in self.resources.take_outgoing() {
            tell(&mut self.clients, &self.places, to.clients(), message);
        }
        for (session, ending) in self.resources.take_endings() {
            if let Some(at) = self.places.of_session(session) {
                self.clients[at].1.end(ending);
            }
        }
        steps.end(Step::Messages);
        let outflow = self.players.send(world, tick, |client, datagram| {
            if let Some(at) = self.places.of_client(client) {
                let link = &mut self.clients[at].1;
                link.sent += datagram.len() as u64;
                link.send(datagram);
            }
        });
        steps.end(Step::Snapshots);
        self.announce(tick);

        let metrics = &self.metrics;
        metrics
            .client_bytes
            .set(i64::from(outflow.most_bytes_per_s));
        metrics.records_dropped.add(outflow.records_dropped as u64);
        metrics
            .snapshots_skipped
            .add(outflow.snapshots_skipped as u64);
        self.metrics.players.set(self.clients.len() as i64);
        self.metrics
            .entities
            .set(self.world.world().live_count() as i64);
        steps.end(Step::Rest);
    }

    /// Runs scripts with the world in their hands, so that what they ask is answered at once.
    fn with_world<R>(&mut self, run: impl FnOnce(&mut Resources) -> R) -> R {
        let api = self.resources.api();
        api.lend(self.world.world_mut());
        let out = run(&mut self.resources);
        api.lend(self.world.world_mut());
        out
    }

    /// Lets new clients in.
    fn admit(&mut self, tick: Tick) {
        for _ in 0..JOINS_PER_TICK {
            let Ok(mut link) = self.joins.try_recv() else {
                break;
            };
            let world = self.world.world_mut();
            let (session, previous) = (link.session, link.previous);
            let joined = self
                .players
                .join(world, session, previous, &link.name, tick);
            let Some(client) = joined else {
                tracing::error!(session = session.0, "no room for the ped of a player");
                link.end(Ending::WorldFull);
                continue;
            };
            // One who comes back is where it was.
            let bucket = self.players.bucket(client).unwrap_or_default();
            link.tell(self.environment.enter(bucket, tick));
            // Before the join, so that they are there when a script of the client starts.
            for convar in self.resources.api().replicated_convars() {
                link.tell(convar);
            }
            self.resources.join(&link, bucket, self.players.ped(client));
            // Said last: whoever reads it may name the player on the console.
            let account = link.principal.account_id();
            match previous {
                Some(previous) => tracing::info!(
                    session = session.0,
                    previous = previous.0,
                    name = link.name,
                    account,
                    "player rejoined"
                ),
                None => {
                    tracing::info!(
                        session = session.0,
                        name = link.name,
                        account,
                        "player joined"
                    );
                }
            }
            self.places.add(client, session, self.clients.len());
            self.clients.push((client, link));
        }
    }

    /// Moves the players that scripts want in another routing bucket.
    fn change_buckets(&mut self, tick: Tick) {
        for (session, bucket) in self.resources.take_moves() {
            let Some(at) = self.places.of_session(session) else {
                continue;
            };
            let (client, link) = &mut self.clients[at];
            let world = self.world.world_mut();
            if !self.players.set_bucket(world, *client, bucket, tick) {
                continue;
            }
            self.metrics.bucket_moves.add(1);
            tracing::debug!(session = session.0, bucket, "player changed routing bucket");
            link.tell(self.environment.enter(bucket, tick));
            self.resources.moved(session, bucket);
        }
    }

    /// Takes what the clients sent since the last tick.
    fn receive(&mut self, tick: Tick) {
        let world = self.world.world_mut();
        for (client, link) in &mut self.clients {
            // Nothing more of a client is looked at once it broke the rules too often.
            let mut ending = None;
            let refused = |stays: bool| (!stays).then_some(Ending::Validation);
            for message in link.messages.drain() {
                ending = ending.or_else(|| match message {
                    ControlMessage::NetEvent {
                        resource,
                        event,
                        payload,
                    } => {
                        let session = link.session;
                        let received = self.resources.receive(session, resource, event, &payload);
                        SimMetrics::scripts(self.metrics.event_rejects, received)
                    }
                    ControlMessage::StateBag { bag, key, value } => {
                        let simulates = matches!(bag, BagScope::Entity(entity)
                            if simulator(world, EntityId::from_bits(entity)) == Some(*client));
                        let session = link.session;
                        let resources = &mut self.resources;
                        let received =
                            resources.receive_state(session, bag, &key, value, simulates);
                        SimMetrics::scripts(self.metrics.state_rejects, received)
                    }
                    message => {
                        let players = &mut self.players;
                        refused(players.receive_control(world, *client, &message, tick))
                    }
                });
            }
            let (datagrams, flooded) = link.inbox.take();
            for datagram in datagrams {
                let bytes = datagram.as_slice();
                self.received += bytes.len() as u64;
                ending = ending.or_else(|| {
                    refused(self.players.receive_datagram(world, *client, bytes, tick))
                });
            }
            if flooded {
                ending = ending.or_else(|| refused(self.players.flooded(*client, tick)));
            }
            if let Some(ending) = ending {
                let session = link.session.0;
                let refused = match ending {
                    Ending::Validation => self.players.refusals(*client),
                    _ => String::new(),
                };
                let name = &link.name;
                tracing::warn!(
                    session,
                    name,
                    ?ending,
                    refused,
                    "session ended: too many rejections"
                );
                link.end(ending);
            }
        }
    }

    /// Takes the clients that are gone out of the world.
    fn part(&mut self, tick: Tick) {
        self.leaving.clear();
        self.clients.retain_mut(|(client, link)| {
            let Some(reason) = link.gone() else {
                return true;
            };
            self.leaving.push((*client, reason));
            self.resources.leave(link.session);
            false
        });
        if self.leaving.is_empty() {
            return;
        }
        // All at once: one by one, each of them costs a look at everything the others were told.
        let world = self.world.world_mut();
        self.players.leave_all(world, &self.leaving, tick);
        self.places.rebuild(&self.clients);
    }

    /// Tells the clients what changed in the environment, and the time once per second.
    fn announce(&mut self, tick: Tick) {
        self.environment.tick(tick, &mut self.announcements);
        for (bucket, message) in self.announcements.drain(..) {
            for (client, link) in &mut self.clients {
                if self.players.bucket(*client) == Some(bucket) {
                    link.tell(message.clone());
                }
            }
        }
        for (client, link) in &mut self.clients {
            // Spread over the second by session, so that ticks stay even.
            if tick.0.wrapping_add(link.session.0) % u32::from(TICK_HZ) == 0 {
                link.tell(ControlMessage::TimeSync {
                    server_tick: tick.0,
                    client_tick: self.players.input_tick(*client).0,
                });
            }
        }
    }

    /// Writes down what went to and came from the clients in the last `us` µs: datagrams, without
    /// the control stream and the framing of QUIC, as a client counts its own.
    fn note_bandwidth(&mut self, us: i64) {
        let per_s = |bytes: u64| bytes * 1_000_000 / us.unsigned_abs().max(1);
        let mut sent = 0;
        for (_, link) in &mut self.clients {
            let bytes = std::mem::take(&mut link.sent);
            self.metrics.client_tx.record(per_s(bytes));
            sent += bytes;
        }
        let received = std::mem::take(&mut self.received);
        let gauge = |bytes| i64::try_from(per_s(bytes)).unwrap_or(i64::MAX);
        self.metrics.tx_bytes.set(gauge(sent));
        self.metrics.rx_bytes.set(gauge(received));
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
        let overrun_log = Throttle::new(Duration::from_secs(60));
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
            // Before the step, as most stalls come in the sleep: in an old tick, everything the
            // clients sent meanwhile would be from the future.
            let now = (begun - started) * hz / 1_000_000;
            if now - number > MAX_BACKLOG {
                tracing::warn!(skipped = now - number, "simulation stalled, ticks skipped");
                number = now;
            }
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
                self.note_bandwidth(elapsed);
                second_started = begun;
                ran = 0;
            }
        }
    }
}

/// Tells every client the same.
fn tell_all(clients: &mut [(ClientId, ClientLink)], message: &ControlMessage) {
    let packed: Arc<[u8]> = match encode_control(message) {
        Ok(packed) => packed.into(),
        Err(error) => {
            tracing::error!(%error, "a message for all clients cannot be sent");
            return;
        }
    };
    for (_, link) in clients {
        link.tell_packed(Arc::clone(&packed));
    }
}

/// Tells the clients of these sessions. What many get is packed here, once for all of them.
fn tell(
    clients: &mut [(ClientId, ClientLink)],
    places: &Places,
    sessions: &[SessionId],
    message: ControlMessage,
) {
    if let &[session] = sessions {
        if let Some(at) = places.of_session(session) {
            clients[at].1.tell(message);
        }
        return;
    }
    let packed: Arc<[u8]> = match encode_control(&message) {
        Ok(packed) => packed.into(),
        Err(error) => {
            tracing::error!(%error, "a message for many clients cannot be sent");
            return;
        }
    };
    for &session in sessions {
        if let Some(at) = places.of_session(session) {
            clients[at].1.tell_packed(Arc::clone(&packed));
        }
    }
}

/// Where each link is in [`Simulation::clients`], by client and by session, so that no message
/// looks for its link among all of them.
#[derive(Default)]
struct Places {
    /// By client id. Ids are the lowest free ones, so this stays as short as the server is full.
    clients: Vec<Option<usize>>,
    sessions: HashMap<SessionId, usize>,
}

impl Places {
    fn add(&mut self, client: ClientId, session: SessionId, at: usize) {
        let id = usize::from(client.0);
        if id >= self.clients.len() {
            self.clients.resize(id + 1, None);
        }
        self.clients[id] = Some(at);
        self.sessions.insert(session, at);
    }

    /// Again from the start, after links left and others moved up.
    fn rebuild(&mut self, clients: &[(ClientId, ClientLink)]) {
        self.clients.clear();
        self.sessions.clear();
        for (at, (client, link)) in clients.iter().enumerate() {
            self.add(*client, link.session, at);
        }
    }

    fn of_client(&self, client: ClientId) -> Option<usize> {
        self.clients.get(usize::from(client.0)).copied().flatten()
    }

    fn of_session(&self, session: SessionId) -> Option<usize> {
        self.sessions.get(&session).copied()
    }
}

/// What the network tasks hold of the simulation.
#[derive(Clone)]
pub struct SimHandle {
    joins: mpsc::Sender<ClientLink>,
    tick: Arc<AtomicU32>,
    offers: watch::Receiver<Arc<Offer>>,
    dropped: Counter,
}

impl SimHandle {
    /// The tick being simulated.
    pub fn tick(&self) -> Tick {
        Tick(self.tick.load(Ordering::Relaxed))
    }

    /// Hands a new client over and returns the end its network task runs.
    pub async fn join(
        &self,
        session: SessionId,
        previous: Option<SessionId>,
        name: String,
        principal: Principal,
    ) -> NetLink {
        let clock = Arc::new(SystemClock);
        let offers = self.offers.clone();
        let (client, net) = link(
            session,
            previous,
            name,
            principal,
            clock,
            offers,
            self.dropped,
        );
        // A join must not be lost: it waits its turn. An error is a server that stops.
        let _ = self.joins.send(client).await;
        net
    }
}

/// The running simulation thread. Dropping it stops the thread.
pub struct SimThread {
    handle: SimHandle,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl SimThread {
    /// Starts the thread on `game`. The receiver resolves when the thread ends, which before
    /// [`SimThread`] is dropped means that it failed.
    pub fn spawn(
        game: Game,
        metrics: SimMetrics,
        recorder: Option<RecordHandle>,
    ) -> std::io::Result<(Self, oneshot::Receiver<()>)> {
        let (joins, new_clients) = mpsc::channel(JOIN_QUEUE);
        let handle = SimHandle {
            joins,
            tick: Arc::new(AtomicU32::new(0)),
            offers: game.resources.offers(),
            dropped: metrics.dropped,
        };
        let mut simulation = Simulation {
            world: WorldTick::new(game.world),
            environment: game.environment,
            players: game.players,
            resources: game.resources,
            announcements: Vec::with_capacity(1),
            clients: Vec::new(),
            places: Places::default(),
            leaving: Vec::new(),
            joins: new_clients,
            tick: Arc::clone(&handle.tick),
            recorder,
            metrics,
            received: 0,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let (alive, ended) = oneshot::channel::<()>();
        let thread = thread::Builder::new()
            .name(THREAD_NAME.to_owned())
            .spawn(move || {
                // Dropped on return and on panic alike.
                let _alive = alive;
                // The scripts belong to this thread from their first line on.
                simulation.with_world(Resources::boot);
                simulation.run(&SystemClock, &stopped, Simulation::step);
                simulation.with_world(Resources::stop);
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
pub mod tests;
