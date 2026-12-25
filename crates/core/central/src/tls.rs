//! TLS ends in the process (services.md open question 1): the certificate of the domain comes from an
//! ACME server by the TLS-ALPN-01 challenge, which is answered on the same port, is kept in a folder
//! and is renewed before it runs out. No proxy stands in front, so the address of a connection is the
//! address of whoever asks.

use std::io::{self, Write as _};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use axum::extract::ConnectInfo;
use axum::http::StatusCode;
use axum::response::IntoResponse as _;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::server::graceful::GracefulShutdown;
use instant_acme::{
    Account, AuthorizationStatus, ChallengeType, Identifier, NewAccount, NewOrder, OrderStatus,
    RetryPolicy,
};
use rustls::ServerConfig;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use sha2::{Digest as _, Sha256};
use sixm_telemetry::clock::Clock;
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use tower::ServiceExt as _;

use crate::mail::ring;
use crate::{AppState, Error, Result, build_router};

/// What the connection of an ACME server that checks the challenge asks for (RFC 8737).
const CHALLENGE: &[u8] = b"acme-tls/1";
/// How long a connection may take to set up TLS, and to send the head of each request.
const HANDSHAKE_PATIENCE: Duration = Duration::from_secs(10);
const HEAD_PATIENCE: Duration = Duration::from_secs(30);
/// How long a request may take with its body and its answer. The largest body is a report of 100 MiB:
/// at 1 Mbit/s that is 14 minutes, and the launcher gives up after 15.
const REQUEST_PATIENCE: Duration = Duration::from_secs(15 * 60);
/// How long requests that run get when the services stop.
const STOP_PATIENCE: Duration = Duration::from_secs(10);
const DAY: i64 = 86_400;
/// A certificate is renewed this long before it runs out, or for the last third of a short one.
const RENEW_BEFORE: i64 = 30 * DAY;
/// From here on a certificate that is not renewed is about to lock everybody out.
const URGENT: i64 = 7 * DAY;
/// The first wait after a certificate was not to be had, and the longest one.
const RETRY: (Duration, Duration) = (Duration::from_secs(60), Duration::from_secs(3600));
/// How long one order may take. The requests to the ACME server have no limit of their own, and one
/// that stalls would end all renewals.
const ORDER_PATIENCE: Duration = Duration::from_secs(5 * 60);
/// How often at least the certificate is looked at: a computer that slept did not count the time.
const LOOK: Duration = Duration::from_secs(12 * 3600);

/// Where the certificate of the services comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tls {
    /// The name that players and servers reach the services at.
    pub domain: String,
    /// The address of the directory of the ACME server.
    pub directory: String,
    /// The root of an ACME server that the system does not trust, such as a test one.
    pub ca_file: Option<PathBuf>,
    /// Where the account and the certificate are kept.
    pub folder: PathBuf,
}

impl Tls {
    /// A folder for each ACME server: a certificate of a test one is of no use with another.
    fn kept(&self) -> PathBuf {
        let id = Sha256::digest(self.directory.as_bytes());
        let id: String = id[..8].iter().map(|byte| format!("{byte:02x}")).collect();
        self.folder.join(id)
    }

    fn certificate_file(&self) -> PathBuf {
        self.kept().join(format!("{}.pem", self.domain))
    }
}

/// What a handshake gets: the certificate, or the answer to the challenge.
#[derive(Debug, Default)]
struct Certificates {
    current: RwLock<Option<Arc<CertifiedKey>>>,
    challenge: RwLock<Option<Arc<CertifiedKey>>>,
}

fn set(slot: &RwLock<Option<Arc<CertifiedKey>>>, key: Option<CertifiedKey>) {
    *slot.write().unwrap_or_else(PoisonError::into_inner) = key.map(Arc::new);
}

impl ResolvesServerCert for Certificates {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let is_challenge = hello
            .alpn()
            .is_some_and(|mut names| names.any(|name| name == CHALLENGE));
        let slot = if is_challenge {
            &self.challenge
        } else {
            &self.current
        };
        slot.read().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

fn acme(error: impl std::fmt::Display) -> Error {
    Error::Certificate(error.to_string())
}

fn server_config(certificates: Arc<Certificates>) -> Result<ServerConfig> {
    let mut config = ServerConfig::builder_with_provider(ring())
        .with_safe_default_protocol_versions()
        .map_err(acme)?
        .with_no_client_auth()
        .with_cert_resolver(certificates);
    config.alpn_protocols = vec![b"http/1.1".to_vec(), CHALLENGE.to_vec()];
    Ok(config)
}

fn certified(
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> Result<CertifiedKey> {
    // Not `CertifiedKey::from_der`: it refuses the critical extension of a challenge.
    let key = rustls::crypto::ring::sign::any_supported_type(&key).map_err(acme)?;
    Ok(CertifiedKey::new(chain, key))
}

/// The answer to a TLS-ALPN-01 challenge: a certificate of our own that carries the digest.
fn challenge_certificate(domain: &str, digest: &[u8]) -> Result<CertifiedKey> {
    let mut params = rcgen::CertificateParams::new(vec![domain.to_owned()]).map_err(acme)?;
    params.custom_extensions = vec![rcgen::CustomExtension::new_acme_identifier(digest)];
    let key = rcgen::KeyPair::generate().map_err(acme)?;
    let certificate = params.self_signed(&key).map_err(acme)?;
    let key = PrivatePkcs8KeyDer::from(key.serialize_der());
    certified(vec![certificate.der().clone()], key.into())
}

/// A certificate as it is kept: the chain and the key in one PEM file.
fn parse(pem: &[u8]) -> Result<(CertifiedKey, Validity)> {
    let chain = CertificateDer::pem_slice_iter(pem)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(acme)?;
    let key = PrivateKeyDer::from_pem_slice(pem).map_err(acme)?;
    let first = chain.first().ok_or_else(|| acme("no certificate"))?;
    let (_, parsed) = x509_parser::parse_x509_certificate(first).map_err(acme)?;
    let validity = Validity {
        from: parsed.validity().not_before.timestamp(),
        until: parsed.validity().not_after.timestamp(),
    };
    Ok((certified(chain, key)?, validity))
}

/// When a certificate is valid, in seconds of Unix time.
#[derive(Clone, Copy, Debug)]
struct Validity {
    from: i64,
    until: i64,
}

impl Validity {
    fn renew_at(self) -> i64 {
        self.until - RENEW_BEFORE.min((self.until - self.from) / 3)
    }
}

/// Writes a file that only the services may read, whole or not at all.
fn write_private(file: &Path, content: &[u8]) -> io::Result<()> {
    let folder = file.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder)?;
    let part = file.with_extension("part");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut written = options.open(&part)?;
    written.write_all(content)?;
    written.sync_all()?;
    std::fs::rename(part, file)
}

async fn account(tls: &Tls) -> Result<Account> {
    let builder = match &tls.ca_file {
        Some(root) => Account::builder_with_root(root),
        None => Account::builder(),
    };
    let builder = builder.map_err(acme)?;
    let file = tls.kept().join("account.json");
    match std::fs::read(&file) {
        Ok(kept) => {
            let credentials = serde_json::from_slice(&kept).map_err(acme)?;
            builder.from_credentials(credentials).await.map_err(acme)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let new = NewAccount {
                contact: &[],
                terms_of_service_agreed: true,
                only_return_existing: false,
            };
            let (account, credentials) = builder
                .create(&new, tls.directory.clone(), None)
                .await
                .map_err(acme)?;
            write_private(&file, &serde_json::to_vec(&credentials).map_err(acme)?)?;
            Ok(account)
        }
        Err(error) => Err(error.into()),
    }
}

/// A new certificate from the ACME server, as it is kept.
async fn order(tls: &Tls, certificates: &Certificates, patience: Duration) -> Result<String> {
    let ordered = tokio::time::timeout(patience, ask(tls, certificates)).await;
    ordered.map_err(|_| {
        let waited = patience.as_secs();
        acme(format!("the ACME server did not finish within {waited} s"))
    })?
}

async fn ask(tls: &Tls, certificates: &Certificates) -> Result<String> {
    let account = account(tls).await?;
    let names = [Identifier::Dns(tls.domain.clone())];
    let mut order = account
        .new_order(&NewOrder::new(&names))
        .await
        .map_err(acme)?;
    let mut authorizations = order.authorizations();
    while let Some(authorization) = authorizations.next().await {
        let mut authorization = authorization.map_err(acme)?;
        match authorization.status {
            AuthorizationStatus::Valid => continue,
            AuthorizationStatus::Pending => {}
            status => return Err(acme(format!("the authorization is {status:?}"))),
        }
        let mut challenge = authorization
            .challenge(ChallengeType::TlsAlpn01)
            .ok_or_else(|| acme("the ACME server offers no TLS-ALPN-01 challenge"))?;
        let answer =
            challenge_certificate(&tls.domain, challenge.key_authorization().digest().as_ref())?;
        set(&certificates.challenge, Some(answer));
        challenge.set_ready().await.map_err(acme)?;
    }
    let status = order
        .poll_ready(&RetryPolicy::default())
        .await
        .map_err(acme)?;
    set(&certificates.challenge, None);
    if status != OrderStatus::Ready {
        return Err(acme(format!(
            "the order is {status:?}: does {} lead to this computer, port 443?",
            tls.domain
        )));
    }
    let key = order.finalize().await.map_err(acme)?;
    let chain = order
        .poll_certificate(&RetryPolicy::default())
        .await
        .map_err(acme)?;
    Ok(format!("{chain}\n{key}"))
}

/// Serves a new certificate and keeps it. One that cannot be written is served all the same: ordering it
/// again at each try would use up what Let's Encrypt gives out for a name in a week.
fn take(tls: &Tls, certificates: &Certificates, pem: &str) -> Result<Validity> {
    let (key, validity) = parse(pem.as_bytes())?;
    let file = tls.certificate_file();
    if let Err(error) = write_private(&file, pem.as_bytes()) {
        tracing::error!(event = "certificate_not_kept", file = %file.display(), %error);
    }
    set(&certificates.current, Some(key));
    Ok(validity)
}

/// Gets a certificate and renews it, forever. `known` is the one that was kept.
async fn keep(
    tls: Tls,
    certificates: Arc<Certificates>,
    clock: Arc<dyn Clock>,
    mut known: Option<Validity>,
) {
    let mut retry = RETRY.0;
    loop {
        let now = clock.unix_ms() / 1000;
        if let Some(wait) = known.map(|it| it.renew_at() - now).filter(|it| *it > 0) {
            tokio::time::sleep(LOOK.min(Duration::from_secs(wait.unsigned_abs()))).await;
            continue;
        }
        let renewed = order(&tls, &certificates, ORDER_PATIENCE)
            .await
            .and_then(|pem| take(&tls, &certificates, &pem));
        match renewed {
            Ok(validity) => {
                tracing::info!(
                    event = "certificate_obtained",
                    domain = %tls.domain,
                    valid_for_s = validity.until - now,
                    renewal_in_s = validity.renew_at() - now,
                );
                (known, retry) = (Some(validity), RETRY.0);
                // Not at once again, also with a clock that is far off.
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
            Err(error) => {
                report(&tls.domain, known.map(|it| it.until - now), &error);
                tokio::time::sleep(retry).await;
                retry = RETRY.1.min(retry * 2);
            }
        }
    }
}

/// `left` is how long the certificate that there is stays valid, in seconds.
fn report(domain: &str, left: Option<i64>, error: &Error) {
    let days_left = left.map_or(0, |it| it / DAY);
    match left {
        // A short certificate is renewed for its last third, and may still have long to go.
        Some(left) if left > RENEW_BEFORE => {
            tracing::warn!(event = "certificate_error", domain, days_left, %error);
        }
        Some(left) if left > URGENT => {
            tracing::error!(event = "certificate_error", domain, days_left, %error);
        }
        Some(_) => tracing::error!(event = "certificate_expiring", domain, days_left, %error),
        None => tracing::error!(event = "certificate_missing", domain, %error),
    }
}

/// Serves the services at `listener` over TLS until `stop` is over, with the certificate of `tls`.
///
/// Until the first certificate is there, every handshake fails except the one of the challenge.
pub async fn serve_tls(
    listener: TcpListener,
    tls: Tls,
    state: AppState,
    stop: impl Future<Output = ()>,
) -> Result<()> {
    let certificates = Arc::new(Certificates::default());
    let mut known = None;
    let file = tls.certificate_file();
    match std::fs::read(&file) {
        Ok(pem) => match parse(&pem) {
            Ok((key, validity)) => {
                set(&certificates.current, Some(key));
                tracing::info!(
                    event = "certificate_loaded",
                    domain = %tls.domain,
                    valid_for_s = validity.until - state.clock.unix_ms() / 1000,
                );
                known = Some(validity);
            }
            Err(error) => {
                tracing::error!(event = "certificate_error", file = %file.display(), %error)
            }
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let acceptor = TlsAcceptor::from(Arc::new(server_config(Arc::clone(&certificates))?));
    let renewal = tokio::spawn(keep(tls, certificates, Arc::clone(&state.clock), known));
    let router = build_router(state);
    let graceful = GracefulShutdown::new();
    let accept = async {
        loop {
            let Ok((stream, peer)) = listener.accept().await else {
                // Too many open files, most likely.
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            let (acceptor, router) = (acceptor.clone(), router.clone());
            tokio::spawn(connection(
                stream,
                peer,
                acceptor,
                router,
                graceful.watcher(),
                REQUEST_PATIENCE,
            ));
        }
    };
    tokio::select! {
        () = accept => {}
        () = stop => {}
    }
    renewal.abort();
    drop(listener);
    if tokio::time::timeout(STOP_PATIENCE, graceful.shutdown())
        .await
        .is_err()
    {
        tracing::warn!(event = "shutdown", "connections were still open");
    }
    Ok(())
}

async fn connection(
    stream: TcpStream,
    peer: SocketAddr,
    acceptor: TlsAcceptor,
    router: axum::Router,
    watcher: hyper_util::server::graceful::Watcher,
    patience: Duration,
) {
    let handshake = tokio::time::timeout(HANDSHAKE_PATIENCE, acceptor.accept(stream));
    let Ok(Ok(stream)) = handshake.await else {
        return;
    };
    // The ACME server has what it wanted with the handshake.
    if stream.get_ref().1.alpn_protocol() == Some(CHALLENGE) {
        return;
    }
    let service = service_fn(move |mut request: hyper::Request<hyper::body::Incoming>| {
        // What the limits of an address go by.
        request.extensions_mut().insert(ConnectInfo(peer));
        let answer = router.clone().oneshot(request);
        async move {
            let late = |_| Ok(StatusCode::REQUEST_TIMEOUT.into_response());
            tokio::time::timeout(patience, answer)
                .await
                .unwrap_or_else(late)
        }
    });
    let connection = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEAD_PATIENCE)
        .serve_connection(TokioIo::new(stream), service);
    // Whoever breaks off is not worth a line.
    let _ = watcher.watch(connection).await;
}

#[cfg(test)]
mod tests {
    use rustls::pki_types::ServerName;
    use rustls::{ClientConfig, RootCertStore};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio_rustls::TlsConnector;

    use super::*;

    const DOMAIN: &str = "services.test";

    fn client(root: &CertificateDer<'static>, alpn: &[u8]) -> TlsConnector {
        let mut roots = RootCertStore::empty();
        roots.add(root.clone()).expect("a root");
        let mut config = ClientConfig::builder_with_provider(ring())
            .with_safe_default_protocol_versions()
            .expect("versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![alpn.to_vec()];
        TlsConnector::from(Arc::new(config))
    }

    /// A certificate of our own, as `keep` would have written one.
    fn kept(tls: &Tls) -> CertificateDer<'static> {
        let made = rcgen::generate_simple_self_signed([DOMAIN.to_owned()]).expect("a certificate");
        let pem = format!("{}{}", made.cert.pem(), made.signing_key.serialize_pem());
        write_private(&tls.certificate_file(), pem.as_bytes()).expect("written");
        made.cert.der().clone()
    }

    /// Settings with a folder of this test alone.
    fn settings(test: &str, directory: &str) -> Tls {
        let folder = format!("sixm-tls-{test}-{}", std::process::id());
        Tls {
            domain: DOMAIN.to_owned(),
            directory: directory.to_owned(),
            ca_file: None,
            folder: std::env::temp_dir().join(folder),
        }
    }

    fn state() -> AppState {
        let config = crate::Config::default();
        AppState::new(
            crate::db::lazy_pool(&config).expect("a pool"),
            crate::SigningKeys::from_entries(&[]).expect("no keys"),
            Arc::new(sixm_telemetry::clock::SystemClock),
        )
    }

    #[tokio::test]
    async fn an_acme_server_that_never_answers_does_not_stop_the_renewals() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let address = listener.local_addr().expect("an address");
        let silent = tokio::spawn(async move {
            let mut open = Vec::new();
            loop {
                open.push(listener.accept().await.expect("a connection"));
            }
        });
        let tls = settings("silent", &format!("https://{address}/dir"));
        let certificates = Certificates::default();
        let ordered = order(&tls, &certificates, Duration::from_millis(200));
        let ordered = tokio::time::timeout(Duration::from_secs(20), ordered).await;
        let error = ordered.expect("given up").expect_err("no certificate");
        assert!(error.to_string().contains("did not finish"), "{error}");
        silent.abort();
    }

    #[test]
    fn a_certificate_that_cannot_be_written_is_served_all_the_same() {
        let tls = settings("unwritable", "https://127.0.0.1:1/dir");
        // A file where the folder of the certificates should be.
        std::fs::write(&tls.folder, "").expect("written");
        let made = rcgen::generate_simple_self_signed([DOMAIN.to_owned()]).expect("a certificate");
        let pem = format!("{}{}", made.cert.pem(), made.signing_key.serialize_pem());
        let certificates = Certificates::default();
        take(&tls, &certificates, &pem).expect("taken");
        assert!(certificates.current.read().expect("a lock").is_some());
        std::fs::remove_file(tls.folder).expect("removed");
    }

    #[tokio::test]
    async fn a_body_that_does_not_come_is_answered_with_408() {
        let tls = settings("slow", "https://127.0.0.1:1/dir");
        let root = kept(&tls);
        let certificates = Arc::new(Certificates::default());
        let pem = std::fs::read(tls.certificate_file()).expect("kept");
        set(&certificates.current, Some(parse(&pem).expect("parsed").0));
        let acceptor = TlsAcceptor::from(Arc::new(server_config(certificates).expect("a config")));
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let address = listener.local_addr().expect("an address");
        let near = TcpStream::connect(address).await.expect("connected");
        let (far, peer) = listener.accept().await.expect("accepted");
        let graceful = GracefulShutdown::new();
        tokio::spawn(connection(
            far,
            peer,
            acceptor,
            build_router(state()),
            graceful.watcher(),
            Duration::from_millis(200),
        ));

        let name = ServerName::try_from(DOMAIN).expect("a name");
        let mut stream = client(&root, b"http/1.1")
            .connect(name, near)
            .await
            .expect("a handshake");
        let request = "POST /v1/sessions HTTP/1.1\r\nhost: services.test\r\n\
            content-type: application/json\r\ncontent-length: 100\r\n\r\n{";
        stream.write_all(request.as_bytes()).await.expect("sent");
        let mut answer = [0; 12];
        let read = stream.read_exact(&mut answer);
        let read = tokio::time::timeout(Duration::from_secs(20), read).await;
        read.expect("answered in time").expect("answered");
        assert_eq!(&answer, b"HTTP/1.1 408");
        std::fs::remove_dir_all(tls.folder).expect("removed");
    }

    #[tokio::test]
    async fn a_kept_certificate_serves_the_services_over_tls_after_a_restart() {
        // Nobody answers there: a kept certificate needs no ACME server.
        let tls = settings("kept", "https://127.0.0.1:1/dir");
        let root = kept(&tls);
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let address = listener.local_addr().expect("an address");
        let state = state();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let served = tokio::spawn(serve_tls(listener, tls.clone(), state, async {
            let _ = stopped.await;
        }));

        let stream = TcpStream::connect(address).await.expect("connected");
        let name = ServerName::try_from(DOMAIN).expect("a name");
        let mut stream = client(&root, b"http/1.1")
            .connect(name, stream)
            .await
            .expect("a handshake");
        let request =
            "GET /v1/signing-keys HTTP/1.1\r\nhost: services.test\r\nconnection: close\r\n\r\n";
        stream.write_all(request.as_bytes()).await.expect("sent");
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).await.expect("answered");
        assert!(
            answer.starts_with(b"HTTP/1.1 200 OK"),
            "{}",
            String::from_utf8_lossy(&answer)
        );

        stop.send(()).expect("still serving");
        served.await.expect("joined").expect("served");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(tls.certificate_file())
                .expect("there")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(tls.folder).expect("removed");
    }

    #[tokio::test]
    async fn only_the_check_of_a_challenge_gets_the_answer_to_it() {
        let certificates = Arc::new(Certificates::default());
        let made = rcgen::generate_simple_self_signed([DOMAIN.to_owned()]).expect("a certificate");
        let key = PrivatePkcs8KeyDer::from(made.signing_key.serialize_der());
        let chain = vec![made.cert.der().clone()];
        set(
            &certificates.current,
            Some(certified(chain, key.into()).expect("a key")),
        );
        let answer = challenge_certificate(DOMAIN, &[7; 32]).expect("an answer");
        let of_challenge = answer.cert[0].clone();
        set(&certificates.challenge, Some(answer));
        let acceptor = TlsAcceptor::from(Arc::new(server_config(certificates).expect("a config")));

        let handshake = async |alpn: &[u8]| {
            let (near, far) = tokio::io::duplex(16 * 1024);
            let name = ServerName::try_from(DOMAIN).expect("a name");
            let connector = client(made.cert.der(), alpn);
            tokio::join!(acceptor.accept(far), connector.connect(name, near)).1
        };
        let got = handshake(b"http/1.1").await.expect("a handshake");
        assert_eq!(
            got.get_ref().1.peer_certificates().expect("one")[0],
            *made.cert.der()
        );
        // The client trusts only the certificate of the domain, so it has to refuse the other one.
        let error = handshake(CHALLENGE).await.expect_err("another certificate");
        assert!(error.to_string().contains("certificate"), "{error}");
        let extension = x509_parser::parse_x509_certificate(&of_challenge)
            .expect("parsed")
            .1;
        let digest = extension
            .extensions()
            .iter()
            .find(|it| it.oid.to_id_string() == "1.3.6.1.5.5.7.1.31")
            .expect("the identifier of the challenge");
        assert!(digest.critical && digest.value.ends_with(&[7; 32]));
    }

    #[test]
    fn a_certificate_is_renewed_thirty_days_before_it_ends_or_for_its_last_third() {
        let long = Validity {
            from: 0,
            until: 90 * DAY,
        };
        assert_eq!(long.renew_at(), 60 * DAY);
        let short = Validity {
            from: 100,
            until: 100 + 90,
        };
        assert_eq!(short.renew_at(), 160);
    }
}
