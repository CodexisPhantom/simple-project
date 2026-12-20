//! Criterion benchmark for the unreliable datagram send path (networking.md §6
//! row 7: `send_datagram_1k` <= 400 ns).
//!
//! Run with `cargo bench -p sixm-net --bench datagram`. The connection is
//! established once over loopback and the measured call is
//! `ConnectionLike::send_datagram` with a 1024-byte payload; the current-thread
//! runtime is not polled during the measurement, so this isolates the send
//! call's own cost (cap check, copy and quinn enqueue).

use std::hint::black_box;
use std::sync::Arc;

use criterion::{Criterion, criterion_group, criterion_main};
use sixm_net::{
    CertificateVerifier, ConnectionLike, NetConfig, QuinnConnection, QuinnTransport,
    ServerIdentity, Transport,
};

struct TrustedCertificate(Vec<u8>);

impl CertificateVerifier for TrustedCertificate {
    fn verify(&self, end_entity_der: &[u8]) -> Result<(), String> {
        if end_entity_der == self.0 {
            Ok(())
        } else {
            Err("unexpected test certificate".to_owned())
        }
    }
}

fn test_identity() -> (ServerIdentity, Vec<u8>) {
    let certificate =
        rcgen::generate_simple_self_signed(vec!["sixm".to_owned()]).expect("generate certificate");
    let cert_der = certificate.cert.der().to_vec();
    let key_der = certificate.signing_key.serialize_der();
    (
        ServerIdentity::from_der(cert_der.clone(), key_der),
        cert_der,
    )
}

fn established_connection() -> (tokio::runtime::Runtime, QuinnConnection, QuinnConnection) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build current-thread runtime");
    let (identity, cert_der) = test_identity();
    let config = NetConfig::default();
    let server = QuinnTransport::server(config.clone(), identity).expect("server transport");
    let client = QuinnTransport::client(config, Arc::new(TrustedCertificate(cert_der)))
        .expect("client transport");
    let (client_conn, server_conn) = runtime.block_on(async move {
        let mut listener = server
            .listen("127.0.0.1:0".parse().expect("loopback address"))
            .await
            .expect("listen");
        let addr = listener.local_addr().expect("listener address");
        let accept = listener.accept();
        let connect = client.connect(addr, sixm_proto::alpn());
        let (server_conn, client_conn) = tokio::join!(accept, connect);
        (client_conn.expect("connect"), server_conn.expect("accept"))
    });
    (runtime, client_conn, server_conn)
}

fn send_datagram_1k(c: &mut Criterion) {
    let (_runtime, client_conn, _server_conn) = established_connection();
    let payload = [0x5Au8; 1024];
    c.bench_function("send_datagram_1k", |b| {
        b.iter(|| {
            client_conn
                .send_datagram(black_box(&payload))
                .expect("1024-byte payload fits the clamped cap");
        });
    });
}

criterion_group!(benches, send_datagram_1k);
criterion_main!(benches);
