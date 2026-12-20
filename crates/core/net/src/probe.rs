//! Throwaway M1 spike 6 probe: QUIC handshake, then 60 s of 30 Hz datagrams to a
//! non-loopback host, with sent/received counters, handshake time and the Win32 error of
//! any failure.
//!
//! Deleted at M1 exit (M1-013). Built on the `sixm-net` transport seam: the echo server
//! uses the same `QuinnTransport` listen/connect path as the client so both ends exercise
//! the code the product will.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sixm_proto::{TARGET_DATAGRAM_PAYLOAD, alpn};
use tokio::runtime::Builder;
use tokio::time::{Instant as TokioInstant, MissedTickBehavior, interval_at};

use crate::config::NetConfig;
use crate::error::{NetError, Result};
use crate::quic::{
    CertificateVerifier, QuinnConnection, QuinnTransport, ServerIdentity, bind_udp_socket,
};
use crate::transport::{ConnectionLike, Transport};

/// Acceptance duration: 60 s of datagrams at 30 Hz.
pub const PROBE_DURATION: Duration = Duration::from_secs(60);
/// Send rate of the probe datagrams.
pub const PROBE_RATE_HZ: u32 = 30;

const ECHO_GRACE: Duration = Duration::from_millis(500);
const CLOSE_FLUSH_TIMEOUT: Duration = Duration::from_millis(500);

/// Result of one probe run; a failed run still carries the counters reached before the failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeReport {
    /// Target the probe connected to.
    pub target: SocketAddr,
    /// Time from opening the QUIC connect to the established connection, if the handshake
    /// succeeded.
    pub handshake: Option<Duration>,
    /// Datagrams sent during the probe window.
    pub sent: u64,
    /// Datagrams received back from the echo server.
    pub received: u64,
    /// Raw OS error (`GetLastError` on Windows) of a failure, when the OS reported one.
    pub win32_error: Option<u32>,
    /// Readable failure text; `None` when no error occurred.
    pub error: Option<String>,
}

impl ProbeReport {
    fn new(target: SocketAddr) -> Self {
        Self {
            target,
            handshake: None,
            sent: 0,
            received: 0,
            win32_error: None,
            error: None,
        }
    }

    fn fail(&mut self, error: NetError) {
        self.win32_error = error
            .io_error()
            .and_then(std::io::Error::raw_os_error)
            .and_then(|code| u32::try_from(code).ok());
        self.error = Some(error.to_string());
    }

    /// `received / sent`, or `0.0` when nothing was sent.
    pub fn ratio(&self) -> f64 {
        if self.sent == 0 {
            0.0
        } else {
            self.received as f64 / self.sent as f64
        }
    }

    /// Whether the probe completed its window with every sent datagram echoed and no error.
    pub fn success(&self) -> bool {
        self.error.is_none() && self.sent > 0 && self.received == self.sent
    }

    /// One-line log form: `spike6 target=... handshake_ms=... sent=... received=... ratio=...
    /// win32_error=... error=...`.
    pub fn summary(&self) -> String {
        let handshake_ms = self.handshake.map_or_else(
            || "none".to_owned(),
            |elapsed| format!("{:.3}", elapsed.as_secs_f64() * 1000.0),
        );
        let win32_error = self
            .win32_error
            .map_or_else(|| "none".to_owned(), |code| code.to_string());
        let error = match &self.error {
            Some(error) => format!("{error:?}"),
            None => "none".to_owned(),
        };
        format!(
            "spike6 target={} handshake_ms={} sent={} received={} ratio={:.3} win32_error={} error={}",
            self.target,
            handshake_ms,
            self.sent,
            self.received,
            self.ratio(),
            win32_error,
            error
        )
    }
}

/// Throwaway verifier for the M1 spike 6 probe only: accepts any server certificate.
///
/// Product certificate pinning replaces this with the M3-018 fingerprint verifier.
#[derive(Debug)]
struct SkipServerVerification;

impl CertificateVerifier for SkipServerVerification {
    fn verify(&self, _end_entity_der: &[u8]) -> std::result::Result<(), String> {
        Ok(())
    }
}

/// Sends one throwaway byte on an explicit-family socket bound for `peer`, returning the
/// raw OS error when the send is refused.
///
/// This uses `UdpSocket::send_to` (`sendto`), while `quinn-udp` transmits with
/// `WSASendMsg` (`sendmsg`); it is not the same syscall, only an early check on the same
/// explicit bind that names an OS refusal (for example `WSAEACCES` 10013) instead of
/// leaving the handshake to time out. The peer discards the invalid QUIC byte.
fn preflight_datagram_send(peer: SocketAddr) -> Result<()> {
    let bind_addr = match peer {
        SocketAddr::V4(_) => SocketAddr::from(([0, 0, 0, 0], 0)),
        SocketAddr::V6(_) => SocketAddr::from(([0u16; 8], 0)),
    };
    let socket = bind_udp_socket(bind_addr)?;
    socket.send_to(&[0], peer)?;
    Ok(())
}

/// Runs the probe synchronously for the in-game DLL and the standalone negative control.
pub fn run_probe_blocking(target: SocketAddr, duration: Duration) -> ProbeReport {
    let runtime = match Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            let mut report = ProbeReport::new(target);
            report.fail(NetError::Io(error));
            return report;
        }
    };
    runtime.block_on(run_probe(target, duration))
}

/// Runs the probe on the current tokio runtime.
pub async fn run_probe(target: SocketAddr, duration: Duration) -> ProbeReport {
    probe_with_grace(target, duration, ECHO_GRACE).await
}

async fn probe_with_grace(target: SocketAddr, duration: Duration, grace: Duration) -> ProbeReport {
    probe_with_config(NetConfig::default(), target, duration, grace).await
}

async fn probe_with_config(
    config: NetConfig,
    target: SocketAddr,
    duration: Duration,
    grace: Duration,
) -> ProbeReport {
    let mut report = ProbeReport::new(target);

    // A preflight send on the same explicit bind surfaces the OS error (for example
    // WSAEACCES) instead of letting quinn's driver log it and leave the handshake to time
    // out.
    if let Err(error) = preflight_datagram_send(target) {
        report.fail(error);
        return report;
    }

    let handshake_timeout = config.handshake_timeout;
    let transport = match QuinnTransport::client(config, Arc::new(SkipServerVerification)) {
        Ok(transport) => transport,
        Err(error) => {
            report.fail(error);
            return report;
        }
    };

    let handshake_start = Instant::now();
    let connection =
        match tokio::time::timeout(handshake_timeout, transport.connect(target, alpn())).await {
            Ok(Ok(connection)) => connection,
            Ok(Err(error)) => {
                report.fail(error);
                return report;
            }
            Err(_) => {
                report.fail(NetError::Transport(format!(
                    "handshake timed out after {} ms",
                    handshake_timeout.as_millis()
                )));
                return report;
            }
        };
    report.handshake = Some(handshake_start.elapsed());

    let max_payload = connection.max_datagram_payload();
    if max_payload == 0 {
        report.fail(NetError::Transport(
            "datagrams are not supported by the peer".to_owned(),
        ));
        close_connection(&connection).await;
        return report;
    }
    let payload_len = TARGET_DATAGRAM_PAYLOAD.min(max_payload);
    let payload = vec![0x53u8; payload_len];
    let expected = (duration.as_secs_f64() * f64::from(PROBE_RATE_HZ)).round() as u64;
    let period = Duration::from_secs_f64(1.0 / f64::from(PROBE_RATE_HZ));
    let mut ticker = interval_at(TokioInstant::now(), period);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

    let mut failure = None;
    while report.sent < expected {
        tokio::select! {
            _ = ticker.tick() => {
                match connection.send_datagram(&payload) {
                    Ok(()) => report.sent += 1,
                    Err(error) => {
                        failure = Some(error);
                        break;
                    }
                }
            }
            received = connection.recv_datagram() => {
                match received {
                    Ok(_) => report.received += 1,
                    Err(error) => {
                        failure = Some(error);
                        break;
                    }
                }
            }
        }
    }

    if failure.is_none() {
        drain_echoes(&connection, grace, &mut report).await;
    }
    if let Some(error) = failure {
        report.fail(error);
    }
    close_connection(&connection).await;
    report
}

async fn close_connection(connection: &QuinnConnection) {
    connection.close();
    let _ = tokio::time::timeout(CLOSE_FLUSH_TIMEOUT, connection.wait_idle()).await;
}

async fn drain_echoes(connection: &QuinnConnection, grace: Duration, report: &mut ProbeReport) {
    let deadline = tokio::time::sleep(grace);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => break,
            received = connection.recv_datagram() => {
                match received {
                    Ok(_) => report.received += 1,
                    Err(_) => break,
                }
            }
        }
    }
}

/// Runs the spike echo server until the process ends, synchronously.
pub fn run_echo_server_blocking(bind: SocketAddr) -> Result<()> {
    let runtime = Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(NetError::Io)?;
    runtime.block_on(echo_server_forever(bind, None))
}

fn generate_identity() -> Result<ServerIdentity> {
    let certificate = rcgen::generate_simple_self_signed(vec!["sixm".to_owned()])
        .map_err(|error| NetError::Config(format!("generate spike certificate: {error}")))?;
    Ok(ServerIdentity::from_der(
        certificate.cert.der().to_vec(),
        certificate.signing_key.serialize_der(),
    ))
}

async fn echo_server_forever(
    bind: SocketAddr,
    ready: Option<tokio::sync::oneshot::Sender<SocketAddr>>,
) -> Result<()> {
    let transport = QuinnTransport::server(NetConfig::default(), generate_identity()?)?;
    let mut listener = transport.listen(bind).await?;
    let local = listener.local_addr()?;
    if let Some(ready) = ready {
        let _ = ready.send(local);
    } else {
        eprintln!(
            "spike6 server listening addr={local} alpn={}",
            String::from_utf8_lossy(alpn())
        );
    }
    loop {
        match listener.accept().await {
            Ok(connection) => {
                tokio::spawn(echo_connection(connection));
            }
            Err(error) => {
                eprintln!("spike6 server accept failed: {error}");
                return Err(error);
            }
        }
    }
}

async fn echo_connection(connection: QuinnConnection) {
    let mut echoed = 0u64;
    loop {
        match connection.recv_datagram().await {
            Ok(payload) => match connection.send_datagram(payload.as_slice()) {
                Ok(()) => echoed += 1,
                Err(error) => {
                    eprintln!("spike6 server echo send failed echoed={echoed}: {error}");
                    break;
                }
            },
            Err(error) => {
                eprintln!("spike6 server connection closed echoed={echoed}: {error}");
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn spawn_echo_server() -> (tokio::task::JoinHandle<Result<()>>, SocketAddr) {
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(echo_server_forever(
            "127.0.0.1:0".parse().expect("loopback"),
            Some(ready_tx),
        ));
        let target = ready_rx.await.expect("server bind address");
        (server, target)
    }

    async fn run_loopback_probe(duration: Duration, grace: Duration) -> ProbeReport {
        let (server, target) = spawn_echo_server().await;
        let report = probe_with_grace(target, duration, grace).await;
        server.abort();
        let _ = server.await;
        report
    }

    #[test]
    fn loopback_echo_handshake_and_datagrams_complete() {
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            let report =
                run_loopback_probe(Duration::from_millis(400), Duration::from_millis(150)).await;
            assert!(report.error.is_none(), "{}", report.summary());
            assert!(report.handshake.is_some(), "{}", report.summary());
            assert_eq!(report.sent, 12, "{}", report.summary());
            assert_eq!(report.received, 12, "{}", report.summary());
            assert_eq!(report.ratio(), 1.0);
            assert!(report.success());
            assert!(report.win32_error.is_none());
            let line = report.summary();
            assert!(line.contains("sent=12"), "{line}");
            assert!(line.contains("received=12"), "{line}");
            assert!(line.contains("win32_error=none"), "{line}");
        });
    }

    #[test]
    fn run_probe_to_a_closed_port_reports_the_handshake_timeout() {
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            let socket = std::net::UdpSocket::bind("127.0.0.1:0").expect("reserve closed port");
            let target = socket.local_addr().expect("reserved address");
            drop(socket);
            let report = tokio::time::timeout(
                Duration::from_secs(10),
                run_probe(target, Duration::from_millis(100)),
            )
            .await
            .expect("probe bounded by the handshake timeout");
            assert!(report.handshake.is_none(), "{}", report.summary());
            assert_eq!(report.sent, 0, "{}", report.summary());
            assert_eq!(report.received, 0, "{}", report.summary());
            assert!(!report.success(), "{}", report.summary());
            let error = report.error.as_ref().expect("closed port reports an error");
            assert!(error.contains("timed out"), "{error}");
            assert!(report.summary().contains("handshake_ms=none"));
        });
    }

    #[test]
    fn probe_transport_refuses_an_oversized_datagram() {
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            let (server, target) = spawn_echo_server().await;
            let transport =
                QuinnTransport::client(NetConfig::default(), Arc::new(SkipServerVerification))
                    .expect("client transport");
            let connection = transport
                .connect(target, alpn())
                .await
                .expect("loopback connect");
            let cap = connection.max_datagram_payload();
            assert!(cap > 0, "loopback peer must support datagrams");
            let oversized = vec![0u8; cap + 1];
            let error = connection
                .send_datagram(&oversized)
                .expect_err("payload over the negotiated cap is refused");
            assert!(
                matches!(error, NetError::DatagramTooLarge { len, cap: error_cap }
                    if len == cap + 1 && error_cap == cap),
                "{error:?}"
            );
            close_connection(&connection).await;
            server.abort();
            let _ = server.await;
        });
    }

    #[test]
    fn probe_report_names_a_win32_error_from_an_io_source() {
        let mut report = ProbeReport::new("192.168.1.10:30210".parse().expect("target"));
        report.fail(NetError::TransportIo {
            message: "preflight".to_owned(),
            source: std::io::Error::from_raw_os_error(10013),
        });
        assert_eq!(report.win32_error, Some(10013));
        let line = report.summary();
        assert!(line.contains("win32_error=10013"), "{line}");
        assert!(line.contains("handshake_ms=none"), "{line}");
        assert!(!report.success());
    }
}
