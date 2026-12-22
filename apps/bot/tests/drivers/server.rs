//! A developer-mode server in the test process: the crates of the real one, wired in a page.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use sixm_common::{ClientId, SessionId, Tick};
use sixm_net::handshake::{ServerSettings, accept};
use sixm_net::{
    AdmissionMode, AdmissionPolicy, ConnectionLike, DevAuth, NetConfig, QuinnConnection,
    QuinnTransport, Rejection, ServerIdentity, SessionRegistry, Transport,
};
use sixm_proto::{ControlMessage, Hello, LeaveReason};
use sixm_sync::{CreateConfig, Creator, ModelList, Players, PlayersConfig};
use sixm_telemetry::SystemClock;
use sixm_telemetry::metrics::Registry;
use sixm_world::WorldTick;
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

const TICK: Duration = Duration::from_micros(33_333);

/// As many as a server in developer mode has.
pub const PLACES: usize = 8;

/// A session and the one the same player left before it.
pub type Join = (u32, Option<u32>);

pub struct Server {
    pub address: SocketAddr,
    game: Arc<Mutex<Game>>,
    _runtime: Runtime,
}

struct Client {
    id: ClientId,
    conn: QuinnConnection,
    control: mpsc::UnboundedSender<ControlMessage>,
}

struct Game {
    world: WorldTick,
    players: Players,
    now: Tick,
    clients: Vec<Client>,
    joins: Vec<Join>,
}

struct Places(usize);

impl AdmissionPolicy for Places {
    fn mode(&self) -> AdmissionMode {
        AdmissionMode::Developer
    }

    fn capacity(&self) -> Option<usize> {
        Some(self.0)
    }

    fn admit(&self, _: &Hello, active: usize) -> Result<(), Rejection> {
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
        let game = Arc::new(Mutex::new(Game {
            world: WorldTick::default(),
            players: Players::new(PlayersConfig::default(), creator, counter("rejects")),
            now: Tick(0),
            clients: Vec::new(),
            joins: Vec::new(),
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
                Arc::new(SystemClock),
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

    pub fn entities(&self) -> usize {
        lock(&self.game).world.world().entities().count()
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
    let (_reader, mut writer) = accepted.stream.split();
    let (control, mut messages) = mpsc::unbounded_channel();
    let id = lock(&game).join(session, admission.previous, &name, &conn, control);

    let write = async {
        while let Some(message) = messages.recv().await {
            let _ = writer.write_control(&message).await;
        }
    };
    let receive = async {
        while let Ok(datagram) = conn.recv_datagram().await {
            let game = &mut *lock(&game);
            let world = game.world.world_mut();
            let bytes = datagram.as_slice();
            let players = &mut game.players;
            assert!(players.receive_datagram(world, id, bytes, game.now));
        }
    };
    tokio::join!(
        async {
            receive.await;
            lock(&game).leave(id);
        },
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
        conn: &QuinnConnection,
        control: mpsc::UnboundedSender<ControlMessage>,
    ) -> ClientId {
        self.joins
            .push((session.0, previous.map(|session| session.0)));
        let world = self.world.world_mut();
        let id = self.players.join(world, session, previous, name, self.now);
        let id = id.expect("room");
        self.clients.push(Client {
            id,
            conn: conn.clone(),
            control,
        });
        id
    }

    /// Lets go of the client, which ends its messages.
    fn leave(&mut self, id: ClientId) {
        let world = self.world.world_mut();
        self.players.leave(world, id, LeaveReason::Quit, self.now);
        self.clients.retain(|client| client.id != id);
    }

    fn tick(&mut self) {
        self.now += 1;
        let now = self.now;
        self.world.advance(now, []);
        self.players.tick(self.world.world_mut(), now);
        let clients = &self.clients;
        let find = |id| clients.iter().find(|client| client.id == id);
        for notice in self.players.notices() {
            if let Some(client) = find(notice.client) {
                let _ = client.control.send(notice.message);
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
