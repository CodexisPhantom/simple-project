//! The simulated link in front of real loopback QUIC, and the same exchange without it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use sixm_net::sim::{LinkConfig, SimConfig, SimTransport};
use sixm_net::{
    CertificateVerifier, Closed, ConnectionLike, NetConfig, NetError, QuinnTransport,
    ServerIdentity, Transport,
};
use sixm_telemetry::SystemClock;
use tokio::time::timeout;

const SEED: u64 = 0x5EED_0061;
const SENT: u32 = 1000;
/// Shorter than the way from the server of a slow link.
const TICK: Duration = Duration::from_millis(33);
/// Far more than anything here takes.
const LIMIT: Duration = Duration::from_secs(30);

struct AnyCertificate;

impl CertificateVerifier for AnyCertificate {
    fn verify(&self, _certificate: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

/// What the client saw of its exchange with an echo server.
struct Exchange {
    /// The numbers that came back, in order.
    datagrams: Vec<u32>,
    /// Time from the first datagram that came back to its answer.
    datagram_rtt: Duration,
    stream_rtt: Duration,
    last_message: Vec<u8>,
    closed: Closed,
}

fn quic_client() -> QuinnTransport {
    QuinnTransport::client(NetConfig::default(), Arc::new(AnyCertificate)).expect("a client")
}

fn simulated(config: SimConfig) -> SimTransport<QuinnTransport> {
    SimTransport::new(quic_client(), config, Arc::new(SystemClock))
}

/// Sends datagrams and a message to a server that returns them, then lets it say goodbye.
async fn exchange(client: impl Transport) -> Exchange {
    let certificate = rcgen::generate_simple_self_signed(vec!["sixm".to_owned()]).expect("a key");
    let identity = ServerIdentity::from_der(
        certificate.cert.der().to_vec(),
        certificate.signing_key.serialize_der(),
    );
    let server = QuinnTransport::server(NetConfig::default(), identity).expect("a server");
    let address = "127.0.0.1:0".parse().expect("an address");
    let mut listener = server.listen(address).await.expect("a listener");
    let address = listener.local_addr().expect("its address");

    let echo = tokio::spawn(async move {
        let connection = listener.accept().await.expect("a client");
        let mut stream = connection.accept_stream().await.expect("its stream");
        let mut buffer = [0; 64];
        let read = stream.read_frame(&mut buffer).await.expect("a message");
        stream.write_frame(&buffer[..read]).await.expect("sent");
        let datagrams = async {
            while let Ok(datagram) = connection.recv_datagram().await {
                connection.send_datagram(datagram.as_slice()).expect("sent");
            }
        };
        let end = async {
            let read = stream.read_frame(&mut buffer).await.expect("the last one");
            assert_eq!(&buffer[..read], b"enough");
        };
        tokio::select! {
            () = datagrams => panic!("the client left"),
            () = end => {}
        }
        // The usual way to end: the last message first, and the close once it has arrived.
        stream.write_frame(b"goodbye").await.expect("sent");
        stream.finish().await.expect("received");
        connection.close_with(7, "done");
    });

    let connection = client
        .connect(address, sixm_proto::alpn())
        .await
        .expect("connected");
    let mut stream = connection.open_stream().await.expect("a stream");
    let mut buffer = [0; 64];
    let started = Instant::now();
    stream.write_frame(b"hello").await.expect("sent");
    let read = stream.read_frame(&mut buffer).await.expect("an answer");
    let stream_rtt = started.elapsed();
    assert_eq!(&buffer[..read], b"hello");

    let started = Instant::now();
    let mut sent_at = Vec::new();
    let mut datagrams = Vec::new();
    let mut datagram_rtt = None;
    let send = async {
        for number in 0..SENT {
            sent_at.push(started.elapsed());
            let bytes = number.to_le_bytes();
            connection.send_datagram(&bytes).expect("sent");
            // Ten at a time: timers are too coarse for one each millisecond.
            if number % 10 == 9 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
        // Time for the last ones to come back.
        tokio::time::sleep(Duration::from_millis(400)).await;
    };
    let receive = async {
        loop {
            let datagram = connection.recv_datagram().await.expect("a datagram");
            let bytes = datagram.as_slice().try_into().expect("four bytes");
            datagram_rtt.get_or_insert((datagrams.len(), started.elapsed()));
            datagrams.push(u32::from_le_bytes(bytes));
        }
    };
    tokio::select! {
        () = send => {}
        () = receive => {}
    }
    let (_, first_back) = datagram_rtt.expect("some came back");
    let datagram_rtt = first_back - sent_at[datagrams[0] as usize];

    stream.write_frame(b"enough").await.expect("sent");
    // The close must not overtake the message sent before it.
    let closed = async {
        // As in the loop of a client: something else happens in every tick, and it waits again.
        loop {
            if let Ok(closed) = timeout(TICK, connection.closed()).await {
                return closed;
            }
        }
    };
    let (closed, read) = tokio::join!(closed, stream.read_frame(&mut buffer));
    let last_message = buffer[..read.expect("a last message")].to_vec();
    assert!(matches!(
        connection.recv_datagram().await,
        Err(NetError::Transport(_))
    ));
    assert!(connection.send_datagram(b"late").is_err());
    echo.await.expect("the server");
    Exchange {
        datagrams,
        datagram_rtt,
        stream_rtt,
        last_message,
        closed,
    }
}

async fn checked(client: impl Transport) -> Exchange {
    let exchange = timeout(LIMIT, exchange(client)).await.expect("in time");
    assert_eq!(exchange.last_message, b"goodbye");
    let reason = "done".to_owned();
    assert_eq!(exchange.closed, Closed::ByPeer { code: 7, reason });
    assert!(exchange.datagrams.is_sorted(), "in order");
    exchange
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_exchange_works_with_and_without_a_link() {
    let nothing = SimConfig {
        up: LinkConfig::default(),
        down: LinkConfig::default(),
        seed: SEED,
    };
    let (real, direct) = tokio::join!(checked(quic_client()), checked(simulated(nothing)));
    for exchange in [real, direct] {
        assert!(exchange.datagrams.iter().copied().eq(0..SENT), "none lost");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_exit_run_link_delays_and_loses_the_same_way_twice() {
    let (first, second, other) = tokio::join!(
        checked(simulated(SimConfig::exit_run(SEED))),
        checked(simulated(SimConfig::exit_run(SEED))),
        checked(simulated(SimConfig::exit_run(SEED + 1))),
    );
    assert_eq!(first.datagrams, second.datagrams);
    assert_ne!(first.datagrams, other.datagrams);
    for exchange in [first, second, other] {
        // 1 % each way out of 1000.
        let lost = SENT as usize - exchange.datagrams.len();
        assert!((5..=40).contains(&lost), "{lost} lost");
        for rtt in [exchange.datagram_rtt, exchange.stream_rtt] {
            assert!(rtt >= Duration::from_millis(100), "{rtt:?}");
        }
    }
}
