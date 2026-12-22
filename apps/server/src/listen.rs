//! Wires the QUIC listener to the handshake and the session registry.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use sixm_net::handshake::{Accepted, ServerSettings, accept};
use sixm_net::queue::Consumer;
use sixm_net::record::RecordHandle;
use sixm_net::{
    Closed, ConnectionLike, NetConfig, NetError, QuinnTransport, Result, ServerIdentity,
    SessionRegistry, Transport,
};
use sixm_proto::ControlMessage;
use sixm_telemetry::metrics::{Registry, export};
use tokio::sync::oneshot;

use crate::sim::{SimHandle, SimThread};

/// How often expired rate buckets and retained sessions are dropped.
const SWEEP_PERIOD: Duration = Duration::from_secs(10);
/// How often the metrics line is logged.
const METRICS_PERIOD: Duration = Duration::from_secs(10);

/// Listens on `bind` until the process is interrupted or the simulation thread ends.
pub fn run(
    config: NetConfig,
    bind: SocketAddr,
    registry: Mutex<SessionRegistry>,
    settings: ServerSettings,
    recorder: Option<RecordHandle>,
    (sim, sim_ended): (SimThread, oneshot::Receiver<()>),
    metrics: &Registry,
) -> Result<()> {
    let mut transport = QuinnTransport::server(config, ephemeral_identity()?)?;
    if let Some(recorder) = recorder {
        transport = transport.with_recorder(recorder);
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async {
            tokio::select! {
                served = serve(&transport, bind, Arc::new(registry), Arc::new(settings), sim.handle()) => served,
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
                    let session = accepted.admission.session.id;
                    let control = sim.join(session).await;
                    let end = hold(&conn, accepted, control).await;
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

/// Writes what the simulation sends to an admitted client until the connection ends.
async fn hold<C: ConnectionLike>(
    conn: &C,
    mut client: Accepted,
    mut control: Consumer<ControlMessage>,
) -> Closed {
    loop {
        let message = tokio::select! {
            end = conn.closed() => return end,
            message = control.recv() => message,
        };
        let Some(message) = message else {
            conn.close_with(0, "server stopping");
            return conn.closed().await;
        };
        // Not raced against `closed`: a write in progress fails by itself when the connection ends.
        if let Err(error) = client.stream.write_control(&message).await {
            tracing::debug!(%error, "control stream lost");
            conn.close_with(0, "control stream lost");
            return conn.closed().await;
        }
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

/// A certificate for this process only.
///
/// The stored identity key arrives with M8-012. Until then a client that pinned this server sees
/// another fingerprint after every restart.
fn ephemeral_identity() -> Result<ServerIdentity> {
    let config = |error: rcgen::Error| NetError::Config(format!("server certificate: {error}"));
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).map_err(config)?;
    let certificate = rcgen::CertificateParams::new(vec!["sixm".to_owned()])
        .and_then(|params| params.self_signed(&key))
        .map_err(config)?;
    tracing::warn!("using a certificate made for this run; its fingerprint changes on restart");
    Ok(ServerIdentity::from_der(
        certificate.der().to_vec(),
        key.serialize_der(),
    ))
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use sixm_common::Tick;
    use sixm_net::handshake::{Joined, ServerSettings, join};
    use sixm_net::{
        CertificateVerifier, ConnectionLike, DevAuth, NetConfig, QuinnConnection, QuinnTransport,
        SessionRegistry, Transport,
    };
    use sixm_proto::limits::MAX_CONTROL_FRAME;
    use sixm_proto::{ControlMessage, Hello, PINNED_BITCODE_WIRE, PROTOCOL, alpn, read_control};
    use sixm_security::admission::AdmissionPolicy;
    use sixm_sync::{Environment, EnvironmentConfig};
    use sixm_telemetry::SystemClock;
    use sixm_telemetry::metrics::Registry;
    use sixm_world::World;
    use tokio::task::JoinHandle;
    use tokio::time::Instant;

    use super::{ephemeral_identity, serve};
    use crate::sim::{SimMetrics, SimThread};

    struct AnyCertificate;

    impl CertificateVerifier for AnyCertificate {
        fn verify(&self, _: &[u8]) -> Result<(), String> {
            Ok(())
        }
    }

    /// A running server and one client that joined it.
    struct Session {
        registry: Arc<Mutex<SessionRegistry>>,
        conn: QuinnConnection,
        joined: Joined,
        server: JoinHandle<sixm_net::Result<()>>,
        _sim: SimThread,
    }

    async fn session() -> Session {
        let config = NetConfig::default();
        let registry = Arc::new(Mutex::new(SessionRegistry::new(
            config.clone(),
            Box::new(DevAuth::default()),
            Box::new(AdmissionPolicy::developer(8)),
            Arc::new(SystemClock),
        )));
        let bind = UdpSocket::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .and_then(|socket| socket.local_addr())
            .expect("a free port");
        let identity = ephemeral_identity().expect("certificate");
        let transport = QuinnTransport::server(config.clone(), identity).expect("transport");
        let metrics = SimMetrics::register(&Registry::new()).expect("metrics");
        let environment = Environment::new(EnvironmentConfig::default(), Tick(0));
        let (sim, _) =
            SimThread::spawn(World::new(), environment, metrics, None).expect("simulation");
        let (sessions, settings) = (Arc::clone(&registry), Arc::new(ServerSettings::default()));
        let handle = sim.handle();
        let server =
            tokio::spawn(async move { serve(&transport, bind, sessions, settings, handle).await });

        let client = QuinnTransport::client(config, Arc::new(AnyCertificate)).expect("client");
        let conn = client.connect(bind, alpn()).await.expect("connect");
        let hello = Hello {
            protocol: PROTOCOL,
            bitcode: PINNED_BITCODE_WIRE,
            client_version: 1,
            game_build_timestamp: 0,
            game_build_hash: 0,
            dev_name: Some("bot-1".to_owned()),
            ticket: None,
        };
        let joined = join(&conn, &hello, Duration::from_secs(5)).await;
        Session {
            registry,
            conn,
            joined: joined.expect("joined"),
            server,
            _sim: sim,
        }
    }

    /// The wiring end to end: a slot is taken by a join and given back by a disconnect.
    #[tokio::test]
    async fn a_client_joins_and_its_slot_is_freed_when_it_leaves() {
        let Session {
            registry,
            conn,
            joined,
            server,
            _sim,
        } = session().await;
        assert_eq!(joined.welcome.session, 1);
        assert_eq!(registry.lock().expect("registry").len(), 1);

        conn.close_with(0, "bye");
        let freed = async {
            while !registry.lock().expect("registry").is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), freed)
            .await
            .expect("the slot is freed");
        assert_eq!(registry.lock().expect("registry").retained_len(), 1);
        server.abort();
    }

    #[tokio::test]
    async fn a_client_is_told_the_environment_then_the_tick_once_per_second() {
        let mut session = session().await;
        let mut heard = Vec::new();
        for index in 0..5 {
            let mut frame = [0u8; MAX_CONTROL_FRAME];
            let read = session.joined.stream.read_frame(&mut frame);
            let len = tokio::time::timeout(Duration::from_secs(5), read)
                .await
                .expect("a message in time")
                .expect("read");
            let message = read_control(&frame[..len]).expect("control message");
            if index == 0 {
                assert!(
                    matches!(message, ControlMessage::Environment { .. }),
                    "{message:?}"
                );
                continue;
            }
            let ControlMessage::TimeSync { server_tick, .. } = message else {
                panic!("{message:?}");
            };
            heard.push((Instant::now(), server_tick));
        }
        for pair in heard.windows(2) {
            assert_eq!(pair[1].1 - pair[0].1, 30, "ticks between two messages");
            let gap = pair[1].0 - pair[0].0;
            assert!(
                gap.abs_diff(Duration::from_secs(1)) <= Duration::from_millis(100),
                "{gap:?} between two messages"
            );
        }
        session.server.abort();
    }
}
