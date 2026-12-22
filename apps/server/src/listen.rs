//! Wires the QUIC listener to the handshake and the session registry.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use sixm_common::Tick;
use sixm_net::handshake::{ServerSettings, accept};
use sixm_net::record::RecordHandle;
use sixm_net::{
    ConnectionLike, NetConfig, NetError, QuinnTransport, Result, ServerIdentity, SessionRegistry,
    Transport,
};

/// How often expired rate buckets and retained sessions are dropped.
const SWEEP_PERIOD: Duration = Duration::from_secs(10);

/// Listens on `bind` until the process is interrupted.
pub fn run(
    config: NetConfig,
    bind: SocketAddr,
    registry: Mutex<SessionRegistry>,
    settings: ServerSettings,
    recorder: Option<RecordHandle>,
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
                served = serve(&transport, bind, Arc::new(registry), Arc::new(settings)) => served,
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
) -> Result<()> {
    let mut listener = transport.listen(bind).await?;
    tracing::info!(address = %listener.local_addr()?, "listening");
    let started = Instant::now();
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
        tokio::spawn(async move {
            // The simulation thread owns the tick once M3-006 lands; until then it is the time.
            let now = || Tick((started.elapsed().as_secs_f64() * 30.0) as u32);
            match accept(&conn, &registry, &settings, now).await {
                Ok(accepted) => {
                    let session = accepted.admission.session.id;
                    let end = conn.closed().await;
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

    use sixm_net::handshake::{ServerSettings, join};
    use sixm_net::{
        CertificateVerifier, ConnectionLike, DevAuth, NetConfig, QuinnTransport, SessionRegistry,
        Transport,
    };
    use sixm_proto::{Hello, PINNED_BITCODE_WIRE, PROTOCOL, alpn};
    use sixm_security::admission::AdmissionPolicy;
    use sixm_telemetry::SystemClock;

    use super::{ephemeral_identity, serve};

    struct AnyCertificate;

    impl CertificateVerifier for AnyCertificate {
        fn verify(&self, _: &[u8]) -> Result<(), String> {
            Ok(())
        }
    }

    /// The wiring end to end: a slot is taken by a join and given back by a disconnect.
    #[tokio::test]
    async fn a_client_joins_and_its_slot_is_freed_when_it_leaves() {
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
        let (sessions, settings) = (Arc::clone(&registry), Arc::new(ServerSettings::default()));
        let server = tokio::spawn(async move { serve(&transport, bind, sessions, settings).await });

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
        assert_eq!(joined.expect("joined").welcome.session, 1);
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
}
