//! Certificate pinning over real handshakes.

use std::net::SocketAddr;
use std::sync::Arc;

use sixm_net::{
    ConnectionLike, Fingerprint, IdentityError, Listener, NetConfig, PinStore, PinnedServer,
    QuinnConnection, QuinnTransport, ServerAddress, ServerIdentity, Transport,
};

/// A listening server with a key of its own.
struct Server {
    listener: Listener<QuinnConnection>,
    addr: SocketAddr,
    fingerprint: Fingerprint,
}

async fn server() -> Server {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).expect("key");
    let certificate = rcgen::CertificateParams::new(vec!["sixm".to_owned()])
        .and_then(|params| params.self_signed(&key))
        .expect("certificate");
    let fingerprint = Fingerprint::of_certificate(certificate.der()).expect("fingerprint");
    let identity = ServerIdentity::from_der(certificate.der().to_vec(), key.serialize_der());
    let listener = QuinnTransport::server(NetConfig::default(), identity)
        .expect("server transport")
        .listen("127.0.0.1:0".parse().expect("address"))
        .await
        .expect("listen");
    let addr = listener.local_addr().expect("address");
    Server {
        listener,
        addr,
        fingerprint,
    }
}

/// Every server of these tests claims to be this one.
fn known() -> ServerAddress {
    ServerAddress::new("play.example.org", 30120).expect("address")
}

/// Connects as a client holding `store`: the verdict, and the text of the connection error.
async fn connect(
    server: &mut Server,
    store: &PinStore,
) -> (Result<(), IdentityError>, Option<String>) {
    let verifier = Arc::new(PinnedServer::new(store, known()));
    let client = QuinnTransport::client(NetConfig::default(), Arc::clone(&verifier) as _)
        .expect("client transport");
    let alpn = sixm_proto::alpn();
    let failure = tokio::select! {
        connected = client.connect(server.addr, alpn) => match connected {
            Ok(conn) => {
                conn.close_with(0, "bye");
                None
            }
            Err(error) => Some(error.to_string()),
        },
        // Drives the server's side; only an accepted client gets here.
        accepted = async {
            let accepted = server.listener.accept().await;
            std::future::pending::<()>().await;
            accepted
        } => panic!("{:?}", accepted.err()),
    };
    let outcome = verifier.outcome().expect("a certificate was presented");
    (outcome, failure)
}

#[tokio::test]
async fn the_first_connection_is_reported_and_the_second_accepted() {
    let mut server = server().await;
    let mut store = PinStore::default();

    let (outcome, failure) = connect(&mut server, &store).await;
    let Err(IdentityError::New { address, presented }) = outcome else {
        panic!("{outcome:?}");
    };
    assert!(failure.is_some(), "an unknown server is not connected to");
    assert_eq!((&address, presented), (&known(), server.fingerprint));

    store.pin(address, presented, 0).expect("a new server");
    let (outcome, failure) = connect(&mut server, &store).await;
    assert_eq!((outcome, failure), (Ok(()), None));
}

#[tokio::test]
async fn another_key_on_a_known_server_is_a_hard_stop() {
    let (original, mut impostor) = (server().await, server().await);
    let mut store = PinStore::default();
    store
        .pin(known(), original.fingerprint, 0)
        .expect("a new server");

    let (outcome, failure) = connect(&mut impostor, &store).await;
    let changed = IdentityError::Changed {
        address: known(),
        pinned: original.fingerprint,
        presented: impostor.fingerprint,
    };
    assert_eq!(outcome, Err(changed));
    let failure = failure.expect("refused");
    assert!(
        failure.contains("pinned fingerprint does not match"),
        "{failure}"
    );
    for fingerprint in [original.fingerprint, impostor.fingerprint] {
        assert!(failure.contains(&fingerprint.to_string()), "{failure}");
    }
}
