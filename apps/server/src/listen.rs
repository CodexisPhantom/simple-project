//! Wires the QUIC listener to the handshake and the session registry.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use sixm_net::handshake::{ServerSettings, accept};
use sixm_net::record::RecordHandle;
use sixm_net::{
    ConnectionLike, NetConfig, NetError, QuinnTransport, Result, ServerIdentity, SessionRegistry,
    Transport, VerifiedIdentity,
};
use sixm_security::{Principal, ServerIdentity as LicenseIdentity, SigningKey};
use sixm_telemetry::metrics::{Registry, export};
use tokio::sync::oneshot;

use crate::sim::{SimHandle, SimThread};

/// How often expired rate buckets and retained sessions are dropped.
const SWEEP_PERIOD: Duration = Duration::from_secs(10);
/// How often the metrics line is logged.
const METRICS_PERIOD: Duration = Duration::from_secs(10);

/// Listens on `bind` until the process is interrupted or the simulation thread ends.
pub fn run(
    (config, identity): (NetConfig, ServerIdentity),
    bind: SocketAddr,
    registry: Arc<Mutex<SessionRegistry>>,
    settings: ServerSettings,
    recorder: Option<RecordHandle>,
    (sim, sim_ended): (SimThread, oneshot::Receiver<()>),
    metrics: &Registry,
) -> Result<()> {
    let mut transport = QuinnTransport::server(config, identity)?;
    if let Some(recorder) = recorder {
        transport = transport.with_recorder(recorder);
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async {
            tokio::select! {
                served = serve(&transport, bind, registry, Arc::new(settings), sim.handle()) => served,
                _ = sim_ended => Err(NetError::Io(std::io::Error::other("the simulation thread ended"))),
                () = log_metrics(metrics) => Ok(()),
                interrupted = tokio::signal::ctrl_c() => {
                    tracing::info!("interrupted, stopping");
                    Ok(interrupted?)
                }
            }
        })
}

async fn serve(
    transport: &QuinnTransport,
    bind: SocketAddr,
    registry: Arc<Mutex<SessionRegistry>>,
    settings: Arc<ServerSettings>,
    sim: SimHandle,
) -> Result<()> {
    let mut listener = transport.listen(bind).await?;
    tracing::info!(address = %listener.local_addr()?, "listening");
    let mut sweep = tokio::time::interval(SWEEP_PERIOD);
    loop {
        let conn = tokio::select! {
            accepted = listener.accept() => accepted?,
            _ = sweep.tick() => {
                registry.lock().unwrap_or_else(PoisonError::into_inner).sweep();
                continue;
            }
        };
        let (registry, settings) = (Arc::clone(&registry), Arc::clone(&settings));
        let sim = sim.clone();
        tokio::spawn(async move {
            match accept(&conn, &registry, &settings, || sim.tick()).await {
                Ok(accepted) => {
                    let admission = accepted.admission;
                    let session = admission.session.id;
                    let VerifiedIdentity { name, account } = admission.identity;
                    // A ticket carries no name.
                    let name = name.unwrap_or_else(|| format!("player {}", session.0));
                    let dev = || Principal::dev(&name);
                    let principal = account.map_or_else(dev, Principal::account);
                    let link = sim.join(session, admission.previous, name, principal);
                    let link = link.await;
                    let end = link.run(&conn, accepted.stream).await;
                    registry
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(session);
                    tracing::info!(session = session.0, ?end, "client left");
                }
                Err(error) => {
                    tracing::debug!(peer = %conn.remote_address(), %error, "no session");
                }
            }
        });
    }
}

/// Logs every metric at a fixed period, forever.
async fn log_metrics(registry: &Registry) {
    let mut samples = Vec::new();
    let mut period = tokio::time::interval(METRICS_PERIOD);
    // The first tick is immediate, before there is anything to report.
    period.tick().await;
    loop {
        period.tick().await;
        registry.snapshot(&mut samples);
        tracing::info!("{}", export::log_line(&samples));
    }
}

/// Where the seed is in the PKCS #8 form of an Ed25519 key (RFC 8410).
const SEED: std::ops::Range<usize> = 16..48;

/// The certificate of the server, and its key: the one of the license file, so that players know the
/// server again. Without one it is for this process only, and a client that pinned this server sees
/// another fingerprint after every restart.
pub fn identity(stored: Option<&LicenseIdentity>) -> Result<(ServerIdentity, SigningKey)> {
    let config = |error: rcgen::Error| NetError::Config(format!("server certificate: {error}"));
    let key = match stored {
        Some(stored) => rcgen::KeyPair::try_from(stored.to_pkcs8().as_slice()),
        None => {
            tracing::warn!(
                "using a certificate made for this run; its fingerprint changes on restart"
            );
            rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519)
        }
    };
    let key = key.map_err(config)?;
    let certificate = rcgen::CertificateParams::new(vec!["sixm".to_owned()])
        .and_then(|params| params.self_signed(&key))
        .map_err(config)?;
    let private = key.serialize_der();
    let seed = private.get(SEED).and_then(|seed| seed.try_into().ok());
    let signing = seed.map(SigningKey::from_seed);
    let signing = signing.filter(|it| it.public_key().as_bytes() == key.public_key_raw());
    let signing = signing.ok_or_else(|| NetError::Config("server key: unknown form".to_owned()))?;
    let certificate = ServerIdentity::from_der(certificate.der().to_vec(), private);
    Ok((certificate, signing))
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use sixm_common::{EntityId, SessionId, Tick};
    use sixm_net::handshake::{CLOSE_VALIDATION, JoinError, Joined, ServerSettings, join};
    use sixm_net::{
        CertificateVerifier, Closed, ConnectionLike, DevAuth, Fingerprint, NetConfig,
        QuinnConnection, QuinnTransport, SessionRegistry, Transport,
    };
    use sixm_proto::limits::MAX_CONTROL_FRAME;
    use sixm_proto::{
        ControlMessage, Hello, LeaveReason, PINNED_BITCODE_WIRE, PROTOCOL, REJECT_AUTH, alpn,
        read_control,
    };
    use sixm_security::admission::{AdmissionPolicy, Gate, LicenseCertificate};
    use sixm_security::{
        PublicKeySet, RegisteredKid, ServerIdentity as LicenseIdentity, SigningKey, TicketClaims,
        Validity,
    };
    use sixm_sync::{Environment, EnvironmentConfig, Replica, SnapshotConfig};
    use sixm_telemetry::SystemClock;
    use sixm_telemetry::metrics::Registry;
    use sixm_world::World;
    use tokio::task::JoinHandle;

    use super::{identity, serve};
    use crate::sim::tests::{no_resources, players};
    use crate::sim::{Game, SimMetrics, SimThread};

    /// Takes every certificate and keeps the fingerprint of the last one.
    #[derive(Default)]
    struct AnyCertificate(Mutex<Option<Fingerprint>>);

    impl CertificateVerifier for AnyCertificate {
        fn verify(&self, certificate: &[u8]) -> Result<(), String> {
            let fingerprint = Fingerprint::of_certificate(certificate);
            *self.0.lock().expect("seen") = Some(fingerprint.map_err(|error| error.to_string())?);
            Ok(())
        }
    }

    /// A running server.
    struct Server {
        registry: Arc<Mutex<SessionRegistry>>,
        address: SocketAddr,
        task: JoinHandle<sixm_net::Result<()>>,
        _sim: SimThread,
    }

    impl Server {
        fn start() -> Self {
            let gate = Gate::without_license(AdmissionPolicy::developer(8), DevAuth::default());
            Self::with(gate, None)
        }

        fn with(gate: Gate, stored: Option<&LicenseIdentity>) -> Self {
            let config = NetConfig::default();
            let registry = Arc::new(Mutex::new(SessionRegistry::new(
                config.clone(),
                Box::new(gate.clone()),
                Box::new(gate),
                Arc::new(SystemClock),
            )));
            let address = UdpSocket::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
                .and_then(|socket| socket.local_addr())
                .expect("a free port");
            let (identity, _) = identity(stored).expect("certificate");
            let transport = QuinnTransport::server(config, identity).expect("transport");
            let rows = Registry::new();
            let metrics = SimMetrics::register(&rows).expect("metrics");
            let game = Game {
                world: World::new(),
                environment: Environment::new(EnvironmentConfig::default(), Tick(0)),
                players: players(&rows),
                resources: no_resources(),
            };
            let (sim, _) = SimThread::spawn(game, metrics, None).expect("simulation");
            let (sessions, settings) = (Arc::clone(&registry), Arc::new(ServerSettings::default()));
            let handle = sim.handle();
            let serving =
                async move { serve(&transport, address, sessions, settings, handle).await };
            Self {
                registry,
                address,
                task: tokio::spawn(serving),
                _sim: sim,
            }
        }

        async fn join(&self, name: &str) -> Client {
            let (conn, joined, _) = self.try_join(Some(name), None).await;
            Client {
                conn,
                joined: joined.expect("joined"),
            }
        }

        async fn try_join(
            &self,
            name: Option<&str>,
            ticket: Option<Vec<u8>>,
        ) -> (QuinnConnection, Result<Joined, JoinError>, Fingerprint) {
            let config = NetConfig::default();
            let seen = Arc::new(AnyCertificate::default());
            let transport = QuinnTransport::client(config, seen.clone());
            let transport = transport.expect("client");
            let conn = transport.connect(self.address, alpn()).await;
            let conn = conn.expect("connect");
            let hello = Hello {
                protocol: PROTOCOL,
                bitcode: PINNED_BITCODE_WIRE,
                client_version: 1,
                game_build_timestamp: 0,
                game_build_hash: 0,
                dev_name: name.map(str::to_owned),
                ticket,
            };
            let joined = join(&conn, &hello, Duration::from_secs(5)).await;
            let fingerprint = seen.0.lock().expect("seen").expect("a certificate");
            (conn, joined, fingerprint)
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    struct Client {
        conn: QuinnConnection,
        joined: Joined,
    }

    impl Client {
        async fn hear(&mut self) -> ControlMessage {
            let mut frame = [0u8; MAX_CONTROL_FRAME];
            let read = self.joined.stream.read_frame(&mut frame);
            let len = tokio::time::timeout(Duration::from_secs(5), read)
                .await
                .expect("a message in time")
                .expect("read");
            read_control(&frame[..len]).expect("control message")
        }
    }

    /// The wiring end to end: a slot is taken by a join and given back by a disconnect.
    #[tokio::test]
    async fn a_client_joins_and_its_slot_is_freed_when_it_leaves() {
        let server = Server::start();
        let client = server.join("bot-1").await;
        let registry = &server.registry;
        assert_eq!(client.joined.welcome.session, 1);
        assert_eq!(registry.lock().expect("registry").len(), 1);

        client.conn.close_with(0, "bye");
        let freed = async {
            while !registry.lock().expect("registry").is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), freed)
            .await
            .expect("the slot is freed");
        assert_eq!(registry.lock().expect("registry").retained_len(), 1);
    }

    /// The whole way of a player to a licensed server, and what the server shows for its identity.
    #[tokio::test]
    async fn a_licensed_server_takes_a_ticket_once_and_shows_its_own_key() {
        let license = LicenseIdentity::generate().expect("a key");
        let own_key = *license.public_key().as_bytes();
        let services = SigningKey::from_seed(&[7; 32]);
        let mut keys = PublicKeySet::new();
        keys.insert(RegisteredKid(1), services.public_key())
            .expect("a key");
        let certificate = LicenseCertificate::new(64);
        let gate = Gate::licensed(certificate, keys, own_key, DevAuth::default());
        let server = Server::with(gate, Some(&license));

        let now = crate::license::unix_now();
        let claims = TicketClaims {
            kid: RegisteredKid(1),
            validity: Validity {
                issued_at: now,
                expires_at: now + 60,
            },
            nonce: 1,
            account: 2,
            session: 3,
            server_key: own_key,
        };
        let ticket = claims.encode(&services).to_vec();
        let (_conn, joined, fingerprint) = server.try_join(None, Some(ticket.clone())).await;
        assert_eq!(joined.expect("joined").welcome.session, 1);
        assert_eq!(fingerprint, license.public_key().fingerprint());
        for (name, ticket) in [(None, Some(ticket)), (Some("bot-1"), None)] {
            let (_conn, refused, _) = server.try_join(name, ticket).await;
            let Err(JoinError::Rejected(reject)) = refused else {
                panic!("{name:?} joined");
            };
            assert_eq!(reject.code, REJECT_AUTH);
        }
    }

    #[tokio::test]
    async fn a_client_is_told_the_environment_then_the_tick_once_per_second() {
        let server = Server::start();
        let mut client = server.join("bot-1").await;
        let first = client.hear().await;
        assert!(
            matches!(first, ControlMessage::Environment { .. }),
            "{first:?}"
        );
        let second = client.hear().await;
        assert!(
            matches!(second, ControlMessage::EntitySpawned { .. }),
            "its ped: {second:?}"
        );
        let mut heard = Vec::new();
        while heard.len() < 4 {
            match client.hear().await {
                ControlMessage::TimeSync { server_tick, .. } => {
                    heard.push(server_tick);
                }
                // This client never says anything.
                ControlMessage::OwnershipRevoked { .. } => {}
                other => panic!("{other:?}"),
            }
        }
        for pair in heard.windows(2) {
            // Thirty ticks are a second. How well the ticks keep to it is for the tests of the clock:
            // on a busy machine a message comes late, however right it is.
            assert_eq!(pair[1] - pair[0], 30, "ticks between two messages");
        }
    }

    #[tokio::test]
    async fn a_client_that_says_goodbye_has_quit() {
        let server = Server::start();
        let mut stays = server.join("bot-1").await;
        let leaves = server.join("bot-2").await;
        leaves.conn.close_with(0, "bye");
        let reason = loop {
            if let ControlMessage::PlayerLeft { reason, .. } = stays.hear().await {
                break reason;
            }
        };
        assert_eq!(reason, LeaveReason::Quit);
    }

    /// The registry and the simulation agree about who comes back.
    #[tokio::test]
    async fn a_player_who_comes_back_has_the_same_number() {
        let server = Server::start();
        let player = |session| {
            let registry = server.registry.lock().expect("registry");
            registry.session(SessionId(session)).map(|it| it.player)
        };
        let client = server.join("bot-1").await;
        let before = player(1);
        client.conn.close_with(0, "bye");
        while player(1).is_some() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let mut again = server.join("bot-1").await;
        assert_eq!(again.joined.welcome.session, 2);
        assert_eq!(player(2), before);
        while !matches!(again.hear().await, ControlMessage::EntitySpawned { .. }) {}
        let other = server.join("bot-2").await;
        assert_ne!(player(other.joined.welcome.session), before);
    }

    /// Bytes both ways, over the real transport.
    #[tokio::test]
    async fn two_clients_are_told_about_each_other_and_a_cheat_is_closed() {
        let server = Server::start();
        let mut first = server.join("bot-1").await;
        let second = server.join("bot-2").await;
        let mut replica = Replica::new(&SnapshotConfig::default());
        let mut names = Vec::new();
        while names.is_empty() || replica.remote().count() == 0 {
            match first.hear().await {
                ControlMessage::EntitySpawned {
                    entity,
                    kind,
                    model,
                } => {
                    let entity = EntityId::from_bits(entity);
                    replica.spawned(entity, kind, model).expect("room");
                }
                ControlMessage::PlayerJoined { session, name } => names.push((session, name)),
                _ => {}
            }
            // The own ped is known first, from the echo.
            let datagram = first.conn.recv_datagram().await.expect("a datagram");
            // Before its `EntitySpawned` a datagram cannot be read.
            let _ = replica.receive(datagram.as_slice());
        }
        assert_eq!(names, [(2, "bot-2".to_owned())]);

        for _ in 0..20 {
            second.conn.send_datagram(&[0xff; 9]).expect("sent");
        }
        let closed = tokio::time::timeout(Duration::from_secs(5), second.conn.closed()).await;
        let Closed::ByPeer { code, .. } = closed.expect("in time") else {
            panic!("not closed by the server");
        };
        assert_eq!(code, u64::from(CLOSE_VALIDATION));
        let left = loop {
            if let ControlMessage::PlayerLeft { session, reason } = first.hear().await {
                break (session, reason);
            }
        };
        assert_eq!(left, (2, LeaveReason::Validation));
    }
}
