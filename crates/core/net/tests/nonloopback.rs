//! QUIC between two hosts, over a real interface (networking.md §2.3, risk R3).
//!
//! Both halves are `#[ignore]`d: they need a second host, and the client takes a minute. Two
//! machines on a LAN, or two network namespaces on Linux. Once with IPv4 and once with IPv6, whose
//! smallest MTU is what a datagram is made to fit.
//!
//! On the first host, with its own address on the LAN. It prints its fingerprint, and answers until
//! it is stopped:
//!
//! ```text
//! SIXM_NET_LISTEN=192.168.1.20:30121 \
//!   cargo test -p sixm-net --test nonloopback -- --ignored --nocapture --exact serve
//! ```
//!
//! It has to be reachable by UDP on that port:
//!
//! ```text
//! Windows  netsh advfirewall firewall add rule name="SixM check" dir=in action=allow ^
//!            protocol=UDP localport=30121
//! Linux    sudo ufw allow 30121/udp
//! ```
//!
//! On the second host, with the fingerprint that was printed and the average that `ping` gives:
//!
//! ```text
//! SIXM_NET_SERVER=192.168.1.20:30121 SIXM_NET_FINGERPRINT=<64 digits> SIXM_NET_PING_MS=0.4 \
//!   cargo test -p sixm-net --release --test nonloopback -- --ignored --nocapture --exact \
//!   a_minute_between_two_hosts
//! ```

use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sixm_net::sim::{LinkConfig, SimConfig, SimTransport};
use sixm_net::{
    ConnectionLike, Fingerprint, Listener, NetConfig, PinStore, PinnedServer, QuinnConnection,
    QuinnTransport, ServerAddress, ServerIdentity, Transport,
};
use sixm_telemetry::SystemClock;

const SEED: u64 = 0x5EED_0072;
const LOSS: f64 = 0.01;
/// How much longer than a ping a datagram and its answer may take, in ms.
const MARGIN_MS: f64 = 5.0;

/// Why an address says nothing about a real network.
fn unfit(address: SocketAddr) -> Option<&'static str> {
    let ip = address.ip().to_canonical();
    if ip.is_loopback() {
        Some("it is a loopback address")
    } else if ip.is_unspecified() {
        Some("it is a wildcard: a sandbox narrows that to loopback")
    } else {
        None
    }
}

fn setting<T: FromStr>(name: &str) -> T {
    let value = std::env::var(name).unwrap_or_else(|_| panic!("set {name}, see the module doc"));
    let parsed = value.parse().ok();
    parsed.unwrap_or_else(|| panic!("{name}={value} cannot be read"))
}

fn address(name: &str) -> SocketAddr {
    let address = setting(name);
    if let Some(why) = unfit(address) {
        panic!("{name}={address}: {why}");
    }
    address
}

async fn listen(address: SocketAddr) -> (Listener<QuinnConnection>, Fingerprint) {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).expect("a key");
    let certificate = rcgen::CertificateParams::new(vec!["sixm".to_owned()])
        .and_then(|params| params.self_signed(&key))
        .expect("a certificate");
    let fingerprint = Fingerprint::of_certificate(certificate.der()).expect("a fingerprint");
    let identity = ServerIdentity::from_der(certificate.der().to_vec(), key.serialize_der());
    let server = QuinnTransport::server(NetConfig::default(), identity).expect("a server");
    (server.listen(address).await.expect("listen"), fingerprint)
}

/// Tells a client its address, and returns its datagrams until it leaves.
async fn answer(connection: QuinnConnection) {
    let peer = connection.remote_address();
    let mut stream = connection.accept_stream().await.expect("its stream");
    let mut buffer = [0; 64];
    stream.read_frame(&mut buffer).await.expect("a message");
    let told = stream.write_frame(peer.to_string().as_bytes()).await;
    told.expect("sent");
    let mut answered = 0;
    while let Ok(datagram) = connection.recv_datagram().await {
        if connection.send_datagram(datagram.as_slice()).is_err() {
            break;
        }
        answered += 1;
    }
    println!("{peer}: answered {answered} datagrams");
}

/// What came back.
struct Exchange {
    /// This side, as the server sees it.
    seen_as: SocketAddr,
    /// Bytes of each datagram.
    payload: usize,
    sent: u32,
    /// Which ones, and after how many ms.
    back: Vec<(u32, f64)>,
}

/// The datagrams of an exchange.
#[derive(Clone, Copy)]
struct Load {
    count: u32,
    period: Duration,
    /// Bytes of each, or as many as fit when there may be fewer.
    payload: usize,
}

/// Number and time of a datagram.
const STAMP: usize = 12;

/// Sends `load` to a server whose key is known, through a link that loses some of it.
async fn exchange(server: SocketAddr, fingerprint: Fingerprint, load: Load) -> Exchange {
    let known = ServerAddress::new(&server.ip().to_string(), server.port()).expect("an address");
    let mut pins = PinStore::default();
    pins.pin(known.clone(), fingerprint, 0).expect("a new one");
    let verifier = Arc::new(PinnedServer::new(&pins, known));
    let client = QuinnTransport::client(NetConfig::default(), Arc::clone(&verifier) as _);
    let lossy = LinkConfig {
        loss: LOSS,
        ..LinkConfig::default()
    };
    let config = SimConfig {
        up: lossy,
        down: lossy,
        seed: SEED,
    };
    let client = SimTransport::new(client.expect("a client"), config, Arc::new(SystemClock));
    let connection = client.connect(server, sixm_proto::alpn()).await;
    let connection = connection.expect("connected");
    assert_eq!(verifier.outcome(), Some(Ok(())), "the pinned server");

    let mut stream = connection.open_stream().await.expect("a stream");
    let mut buffer = [0; 64];
    stream.write_frame(b"who am I?").await.expect("sent");
    let read = stream.read_frame(&mut buffer).await.expect("an answer");
    let seen_as = std::str::from_utf8(&buffer[..read]).expect("UTF-8");
    let seen_as = seen_as.parse().expect("an address");

    let payload = load.payload.min(connection.max_datagram_payload());
    let started = Instant::now();
    let mut back = Vec::new();
    let send = async {
        let mut bytes = vec![0; payload];
        let mut ticks = tokio::time::interval(load.period);
        for number in 0..load.count {
            ticks.tick().await;
            bytes[..4].copy_from_slice(&number.to_le_bytes());
            let now_us = started.elapsed().as_micros() as u64;
            bytes[4..STAMP].copy_from_slice(&now_us.to_le_bytes());
            connection.send_datagram(&bytes).expect("sent");
        }
        // Time for the last ones to come back.
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    let receive = async {
        loop {
            let datagram = connection.recv_datagram().await.expect("a datagram");
            let bytes = datagram.as_slice();
            assert_eq!(bytes.len(), payload);
            let number = u32::from_le_bytes(bytes[..4].try_into().expect("four bytes"));
            let sent_us = u64::from_le_bytes(bytes[4..STAMP].try_into().expect("eight bytes"));
            let took_us = started.elapsed().as_micros() as u64 - sent_us;
            back.push((number, took_us as f64 / 1_000.0));
        }
    };
    tokio::select! {
        () = send => {}
        () = receive => {}
    }
    connection.close_with(0, "bye");
    // Nothing says when the goodbye has left.
    tokio::time::sleep(Duration::from_millis(100)).await;
    Exchange {
        seen_as,
        payload,
        sent: load.count,
        back,
    }
}

/// The same exchange inside this process, which loses what the simulated link loses and no more:
/// what is received waits in a buffer of a few KB, so the datagrams are small.
async fn exchange_alone(count: u32) -> Exchange {
    let (mut listener, fingerprint) = listen(SocketAddr::from(([127, 0, 0, 1], 0))).await;
    let server = listener.local_addr().expect("its address");
    tokio::spawn(async move { answer(listener.accept().await.expect("a client")).await });
    let load = Load {
        count,
        period: Duration::from_millis(1),
        payload: STAMP,
    };
    exchange(server, fingerprint, load).await
}

fn numbers(exchange: &Exchange) -> Vec<u32> {
    exchange.back.iter().map(|(number, _)| *number).collect()
}

/// The median, the 99th percentile and the longest of the round trips, in ms.
fn round_trips(exchange: &Exchange) -> [f64; 3] {
    let mut sorted: Vec<_> = exchange.back.iter().map(|(_, ms)| *ms).collect();
    sorted.sort_by(f64::total_cmp);
    let last = sorted.len() - 1;
    [last / 2, last * 99 / 100, last].map(|index| sorted[index])
}

#[tokio::test]
#[ignore = "needs a second host, see the module doc"]
async fn serve() {
    let (mut listener, fingerprint) = listen(address("SIXM_NET_LISTEN")).await;
    let address = listener.local_addr().expect("its address");
    println!("listening on {address}\nSIXM_NET_FINGERPRINT={fingerprint}");
    while let Ok(connection) = listener.accept().await {
        println!("{}: connected", connection.remote_address());
        tokio::spawn(answer(connection));
    }
}

#[tokio::test]
#[ignore = "needs a second host, see the module doc"]
async fn a_minute_between_two_hosts() {
    let server = address("SIXM_NET_SERVER");
    let ping_ms: f64 = setting("SIXM_NET_PING_MS");
    let load = Load {
        count: 1_800,
        period: Duration::from_micros(33_333),
        payload: usize::MAX,
    };
    let real = exchange(server, setting("SIXM_NET_FINGERPRINT"), load).await;
    let [p50, p99, max] = round_trips(&real);
    println!(
        "server={server} seen_as={} payload={} sent={} back={} rtt_ms p50={p50:.2} p99={p99:.2} \
         max={max:.2} ping_ms={ping_ms}",
        real.seen_as,
        real.payload,
        real.sent,
        real.back.len()
    );
    assert_eq!(real.seen_as.is_ipv4(), server.is_ipv4(), "one family");
    assert_eq!(unfit(real.seen_as), None, "seen as {}", real.seen_as);
    let alone = exchange_alone(real.sent).await;
    assert_eq!(
        numbers(&real),
        numbers(&alone),
        "the network lost datagrams, and not only the simulated link"
    );
    assert!(
        p99 <= ping_ms + MARGIN_MS,
        "{p99} ms, with a ping of {ping_ms} ms"
    );
}

/// What the check rests on, without a second host.
#[tokio::test]
async fn the_same_link_loses_the_same_datagrams_again() {
    let (first, second) = (exchange_alone(400).await, exchange_alone(400).await);
    assert_eq!(numbers(&first), numbers(&second));
    let lost = first.sent as usize - first.back.len();
    assert!((1..=30).contains(&lost), "{lost} of 400 lost");
}

#[test]
fn loopback_and_wildcard_addresses_prove_nothing() {
    for (address, fits) in [
        ("192.168.1.20:30121", true),
        ("[fd00::20]:30121", true),
        ("127.0.0.1:30121", false),
        ("[::1]:30121", false),
        ("[::ffff:127.0.0.1]:30121", false),
        ("0.0.0.0:30121", false),
        ("[::]:30121", false),
    ] {
        let parsed = address.parse().expect("an address");
        assert_eq!(unfit(parsed).is_none(), fits, "{address}");
    }
}
