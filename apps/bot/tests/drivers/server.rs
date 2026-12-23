//! A developer-mode server in the test process: the crates of the real one, wired in a page.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use sixm_common::{ClientId, EntityId, SessionId, Tick};
use sixm_net::handshake::{CLOSE_VALIDATION, ServerSettings, accept};
use sixm_net::inbox::{Inbox, inbox};
use sixm_net::{
    AdmissionMode, AdmissionPolicy, ConnectionLike, DevAuth, NetConfig, QuinnConnection,
    QuinnTransport, Rejection, ServerIdentity, SessionRegistry, Transport, VerifiedIdentity,
};
use sixm_proto::limits::MAX_CONTROL_FRAME;
use sixm_proto::{ControlMessage, LeaveReason, read_control};
use sixm_scripting::{LuaHost, Received, Violation};
use sixm_security::{EventId, ResourceId};
use sixm_sync::{
    CreateConfig, Creator, Environment, EnvironmentConfig, ModelList, Players, PlayersConfig,
};
use sixm_telemetry::metrics::Registry;
use sixm_telemetry::{Clock, MonotonicUs, SystemClock};
use sixm_world::{EntityKind, WorldTick};
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

use crate::scripts::echo;

const TICK: Duration = Duration::from_micros(33_333);

/// As many as a server in developer mode has.
pub const PLACES: usize = 8;

/// Where the car of the server is.
const CAR: [f32; 3] = [6.0, 3.0, 0.0];

/// The one weather of the server.
pub const WEATHER: u16 = 3;

/// A session and the one the same player left before it.
pub type Join = (u32, Option<u32>);

pub struct Server {
    pub address: SocketAddr,
    game: Arc<Mutex<Game>>,
    _runtime: Runtime,
}

struct Client {
    id: ClientId,
    session: SessionId,
    conn: QuinnConnection,
    control: mpsc::UnboundedSender<ControlMessage>,
    inbox: Inbox,
}

struct Game {
    world: WorldTick,
    players: Players,
    environment: Environment,
    scripts: LuaHost,
    now: Tick,
    clients: Vec<Client>,
    joins: Vec<Join>,
    driven_m: f32,
}

/// For who is let in. A server takes ten connections a minute from one address, and a test has no
/// time for that.
struct FastClock;

impl Clock for FastClock {
    fn monotonic_us(&self) -> MonotonicUs {
        MonotonicUs(SystemClock.monotonic_us().0 * 4)
    }

    fn unix_ms(&self) -> i64 {
        SystemClock.unix_ms()
    }
}

struct Places(usize);

impl AdmissionPolicy for Places {
    fn mode(&self) -> AdmissionMode {
        AdmissionMode::Developer
    }

    fn capacity(&self) -> Option<usize> {
        Some(self.0)
    }

    fn admit(&self, _: &VerifiedIdentity, active: usize) -> Result<(), Rejection> {
        if active < self.0 {
            return Ok(());
        }
        Err(Rejection::Capacity {
            limit: self.0 as u16,
        })
    }
}

impl Server {
    pub fn start() -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        let metrics = Registry::new();
        let counter = |name| metrics.counter(name).expect("new registry");
        let creator = Creator::new(
            CreateConfig::default(),
            ModelList::default(),
            counter("denied"),
            counter("spawned"),
        );
        let mut world = WorldTick::default();
        // For the scenarios that need one.
        world
            .world_mut()
            .spawn(EntityKind::Vehicle, 2, CAR, 0.0, 0)
            .expect("room");
        // A heartbeat every 5 s, for a test to see some.
        let sky = EnvironmentConfig {
            weather: WEATHER,
            heartbeat_ticks: 150,
            ..EnvironmentConfig::default()
        };
        let game = Arc::new(Mutex::new(Game {
            world,
            players: Players::new(PlayersConfig::default(), creator, counter("rejects")),
            environment: Environment::new(sky, Tick(0)),
            scripts: echo(),
            now: Tick(0),
            clients: Vec::new(),
            joins: Vec::new(),
            driven_m: 0.0,
        }));

        let address = runtime.block_on(async {
            let certificate = rcgen::generate_simple_self_signed(vec!["sixm".to_owned()]);
            let certificate = certificate.expect("certificate");
            let identity = ServerIdentity::from_der(
                certificate.cert.der().to_vec(),
                certificate.signing_key.serialize_der(),
            );
            let config = NetConfig::default();
            let transport = QuinnTransport::server(config.clone(), identity).expect("server");
            let any_port = SocketAddr::from(([127, 0, 0, 1], 0));
            let mut listener = transport.listen(any_port).await.expect("listen");
            let address = listener.local_addr().expect("address");
            let registry = Arc::new(Mutex::new(SessionRegistry::new(
                config,
                Box::new(DevAuth::default()),
                Box::new(Places(PLACES)),
                Arc::new(FastClock),
            )));
            let to_accept = Arc::clone(&game);
            tokio::spawn(async move {
                while let Ok(conn) = listener.accept().await {
                    tokio::spawn(serve(conn, Arc::clone(&registry), Arc::clone(&to_accept)));
                }
            });
            tokio::spawn(tick(Arc::clone(&game)));
            address
        });
        Self {
            address,
            game,
            _runtime: runtime,
        }
    }

    pub fn joins(&self) -> Vec<Join> {
        lock(&self.game).joins.clone()
    }

    pub fn peds(&self) -> usize {
        let game = lock(&self.game);
        let world = game.world.world();
        let kinds = world.entities().map(|entity| world.kind(entity));
        kinds.filter(|kind| *kind == Some(EntityKind::Ped)).count()
    }

    /// How far the car went.
    pub fn driven_m(&self) -> f32 {
        lock(&self.game).driven_m
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One client, from its `Hello` to its goodbye.
async fn serve(
    conn: QuinnConnection,
    registry: Arc<Mutex<SessionRegistry>>,
    game: Arc<Mutex<Game>>,
) {
    let now = || lock(&game).now;
    let settings = ServerSettings::default();
    let Ok(accepted) = accept(&conn, &registry, &settings, now).await else {
        return;
    };
    let admission = accepted.admission;
    let session = admission.session.id;
    let name = admission.identity.name.unwrap_or_default();
    let (mut reader, mut writer) = accepted.stream.split();
    let (control, mut messages) = mpsc::unbounded_channel();
    let dropped = Registry::new().counter("dropped").expect("new registry");
    let (mut arrived, inbox) = inbox(Arc::new(SystemClock), dropped);
    let client = |id| Client {
        id,
        session,
        conn: conn.clone(),
        control,
        inbox,
    };
    let id = lock(&game).join(session, admission.previous, &name, client);

    let write = async {
        while let Some(message) = messages.recv().await {
            let _ = writer.write_control(&message).await;
        }
    };
    let receive = async {
        while let Ok(datagram) = conn.recv_datagram().await {
            arrived.receive(datagram);
        }
    };
    let listen = async {
        let mut frame = [0; MAX_CONTROL_FRAME];
        while let Ok(len) = reader.read_frame(&mut frame).await {
            let message = read_control(&frame[..len]).expect("a readable message");
            let game = &mut *lock(&game);
            if let ControlMessage::NetEvent {
                resource,
                event,
                payload,
            } = message
            {
                let (resource, event) = (ResourceId(resource), EventId(event));
                let received = game.scripts.receive(session, resource, event, &payload);
                if let Received::Disconnect(violation) = received {
                    let reason = match violation {
                        Violation::Rate => "too many net events",
                        Violation::Schema => "event schema violations",
                    };
                    conn.close_with(CLOSE_VALIDATION, reason);
                }
                continue;
            }
            let (world, now) = (game.world.world_mut(), game.now);
            assert!(game.players.receive_control(world, id, &message, now));
        }
    };
    tokio::join!(
        async {
            receive.await;
            lock(&game).leave(id);
        },
        listen,
        write
    );
    lock(&registry).remove(session);
}

async fn tick(game: Arc<Mutex<Game>>) {
    let mut interval = tokio::time::interval(TICK);
    loop {
        interval.tick().await;
        lock(&game).tick();
    }
}

impl Game {
    fn join(
        &mut self,
        session: SessionId,
        previous: Option<SessionId>,
        name: &str,
        client: impl FnOnce(ClientId) -> Client,
    ) -> ClientId {
        self.joins
            .push((session.0, previous.map(|session| session.0)));
        let world = self.world.world_mut();
        let id = self.players.join(world, session, previous, name, self.now);
        let id = id.expect("room");
        let client = client(id);
        let _ = client.control.send(self.environment.enter(0, self.now));
        self.clients.push(client);
        self.scripts.join(session);
        id
    }

    /// Lets go of the client, which ends its messages.
    fn leave(&mut self, id: ClientId) {
        let world = self.world.world_mut();
        self.players.leave(world, id, LeaveReason::Quit, self.now);
        let gone = self.clients.extract_if(.., |client| client.id == id);
        gone.for_each(|client| self.scripts.leave(client.session));
    }

    fn tick(&mut self) {
        self.now += 1;
        let now = self.now;
        self.world.advance(now, []);
        for client in &mut self.clients {
            let (world, id) = (self.world.world_mut(), client.id);
            let (datagrams, is_flood) = client.inbox.take();
            let mut stays = true;
            for datagram in datagrams {
                let bytes = datagram.as_slice();
                stays = stays && self.players.receive_datagram(world, id, bytes, now);
            }
            if !stays || is_flood && !self.players.flooded(id, now) {
                client
                    .conn
                    .close_with(CLOSE_VALIDATION, "too many rejections");
            }
        }
        let world = self.world.world();
        let is_car = |it: &EntityId| world.kind(*it) == Some(EntityKind::Vehicle);
        let car = world.entities().find(is_car);
        if let Some([x, y, _]) = car.and_then(|car| world.position(car)) {
            self.driven_m = self.driven_m.max((x - CAR[0]).hypot(y - CAR[1]));
        }
        self.players.tick(self.world.world_mut(), now);
        self.scripts.tick();
        for outgoing in self.scripts.take_outgoing() {
            let mut clients = self.clients.iter();
            let client = clients.find(|client| Some(client.session) == outgoing.to);
            if let Some(client) = client {
                let _ = client.control.send(outgoing.message);
            }
        }
        let clients = &self.clients;
        let find = |id| clients.iter().find(|client| client.id == id);
        for notice in self.players.notices() {
            if let Some(client) = find(notice.client) {
                let _ = client.control.send(notice.message);
            }
        }
        let mut announcements = Vec::new();
        self.environment.tick(now, &mut announcements);
        for (_, message) in announcements {
            for client in clients {
                let _ = client.control.send(message.clone());
            }
        }
        if now.0.is_multiple_of(30) {
            for client in clients {
                let _ = client.control.send(ControlMessage::TimeSync {
                    server_tick: now.0,
                    client_tick: 0,
                });
            }
        }
        self.players.send(self.world.world(), now, |id, bytes| {
            if let Some(client) = find(id) {
                let _ = client.conn.send_datagram(bytes);
            }
        });
    }
}
