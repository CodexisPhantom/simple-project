//! The recording file format, and a session captured from both ends.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sixm_common::Tick;
use sixm_net::handshake::{ServerSettings, accept, join};
use sixm_net::record::format::{HEADER_BYTES, marked_connection};
use sixm_net::record::{
    CaptureRole, RecordConfig, RecordError, RecordHeader, RecordKind, RecordReader, Recording,
};
use sixm_net::{
    AdmissionMode, AdmissionPolicy, CertificateVerifier, ConnectionLike, DevAuth, NetConfig,
    QuinnTransport, Rejection, ServerIdentity, SessionRegistry, Transport, VerifiedIdentity,
};
use sixm_proto::{ControlMessage, Hello, PINNED_BITCODE_WIRE, PROTOCOL, alpn, read_control};
use sixm_telemetry::SystemClock;

/// A recording file that is removed at the end of the test.
struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str) -> Self {
        let file = format!("sixm-record-{}-{name}.sixmrec", std::process::id());
        Self(std::env::temp_dir().join(file))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).ok();
    }
}

fn header() -> RecordHeader {
    RecordHeader {
        game_build_timestamp: 1_794_606_036,
        image_hash: *b"0123456789ab",
        session: 0x0102_0304_0506_0708,
        created_unix_ms: 1_700_000_000_123,
        sixm_version: [1, 2, 3],
        first_tick: 77,
        ..RecordHeader::new(CaptureRole::Server, "d1 test")
    }
}

/// The bytes of a recording with one 3-byte datagram.
fn recording(name: &str) -> Vec<u8> {
    let file = TempFile::new(name);
    let recording = Recording::create(
        &file.0,
        &RecordConfig::default(),
        &header(),
        Arc::new(SystemClock),
        None,
    )
    .expect("create");
    let connection = recording.handle().connection();
    connection.record(RecordKind::DatagramIn, b"abc");
    let summary = recording.finish();
    let bytes = std::fs::read(&file.0).expect("read back");
    assert_eq!(summary.bytes, bytes.len() as u64);
    bytes
}

fn refusal(bytes: &[u8]) -> RecordError {
    let mut reader = match RecordReader::new(bytes) {
        Ok(reader) => reader,
        Err(error) => return error,
    };
    loop {
        match reader.next_frame() {
            Ok(Some(_)) => {}
            Ok(None) => panic!("the recording is accepted"),
            Err(error) => return error,
        }
    }
}

/// observability.md §7.2, byte for byte.
#[test]
fn the_header_is_where_the_plan_puts_it() {
    let bytes = recording("layout");
    assert_eq!(&bytes[..8], b"SIXMSREC");
    assert_eq!(bytes[8..12], [1, 0, 0, 0]);
    assert_eq!(bytes[12..16], [1, 0, 0, 0], "protocol 0.1");
    assert_eq!(bytes[16..20], 1_794_606_036u32.to_le_bytes());
    assert_eq!(&bytes[20..32], b"0123456789ab");
    assert_eq!(bytes[32..40], [8, 7, 6, 5, 4, 3, 2, 1]);
    assert_eq!(bytes[40..48], 1_700_000_000_123u64.to_le_bytes());
    assert_eq!(bytes[48..52], [30, 0, 0, 0]);
    assert_eq!(bytes[52..60], [1, 0, 2, 0, 3, 0, 1, 0]);
    assert_eq!(bytes[60..64], [77, 0, 0, 0]);
    assert_eq!(&bytes[64..72], b"d1 test\0");
    // A marker frame of 21 bytes, then the datagram.
    let frame = &bytes[HEADER_BYTES + 21..];
    assert_eq!(frame[..8], [1, 0, 3, 0, 77, 0, 0, 0]);
    assert_eq!(&frame[16..], b"abc");

    let reader = RecordReader::new(bytes.as_slice()).expect("valid");
    assert_eq!(*reader.header(), header());
}

/// observability.md §7.6: the message and the exit code of every refusal.
#[test]
fn each_refusal_has_its_message_and_exit_code() {
    let good = recording("matrix");
    let patched = |at: usize, bytes: &[u8]| {
        let mut copy = good.clone();
        copy[at..at + bytes.len()].copy_from_slice(bytes);
        copy
    };
    let frame = HEADER_BYTES + 21;
    let cases: [(Vec<u8>, &str, u8); 11] = [
        (
            patched(0, b"RIFF"),
            "not a SixM netcode recording: bad magic at byte 0",
            1,
        ),
        (patched(8, &[2]), "record format 2, this build reads 1", 3),
        (
            patched(12, &[7]),
            "recording speaks protocol 7, this build speaks 1; \
             re-record with a build at protocol 7 or migrate the file",
            4,
        ),
        (Vec::new(), "recording is cut short at byte 0", 1),
        (good[..127].to_vec(), "recording is cut short at byte 0", 1),
        (patched(10, &[8]), "invalid header flags at byte 10", 1),
        (patched(58, &[2]), "invalid capture role at byte 58", 1),
        (patched(frame, &[9]), "invalid record kind at byte 149", 1),
        (
            patched(frame + 2, &[4]),
            "recording is cut short at byte 149",
            1,
        ),
        (
            patched(frame + 2, &641u16.to_le_bytes()),
            "invalid record length at byte 151",
            1,
        ),
        (
            good[..frame + 7].to_vec(),
            "recording is cut short at byte 149",
            1,
        ),
    ];
    for (bytes, message, exit_code) in cases {
        let error = refusal(&bytes);
        assert_eq!(error.to_string(), message);
        assert_eq!(error.exit_code(), exit_code, "{message}");
    }
    // A layout this build cannot read is reported before the protocol inside it.
    let mut both = patched(12, &[7]);
    both[8] = 2;
    assert_eq!(refusal(&both).exit_code(), 3);
}

struct AnyCertificate;

impl CertificateVerifier for AnyCertificate {
    fn verify(&self, _: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

struct OpenPolicy;

impl AdmissionPolicy for OpenPolicy {
    fn mode(&self) -> AdmissionMode {
        AdmissionMode::Developer
    }

    fn capacity(&self) -> Option<usize> {
        None
    }

    fn admit(&self, _: &VerifiedIdentity, _: usize) -> Result<(), Rejection> {
        Ok(())
    }
}

/// The frames of a file, markers turned into the connection number of what follows.
fn frames(file: &TempFile, role: CaptureRole) -> Vec<(u32, RecordKind, Vec<u8>)> {
    let mut reader = RecordReader::open(&file.0).expect("valid recording");
    assert_eq!(reader.header().role, role);
    assert!(reader.header().flags.is_empty());
    let (mut connection, mut frames) = (None, Vec::new());
    while let Some(frame) = reader.next_frame().expect("valid frame") {
        if frame.kind == RecordKind::Marker {
            connection = marked_connection(frame.payload);
            continue;
        }
        let connection = connection.expect("a marker comes first");
        frames.push((connection, frame.kind, frame.payload.to_vec()));
    }
    frames
}

/// One session, recorded by the server and by the client: each file validates, says whose it is,
/// and holds the same bytes seen from the other side.
#[tokio::test]
async fn both_ends_of_a_session_record_the_same_bytes() {
    let (server_file, client_file) = (TempFile::new("server"), TempFile::new("client"));
    let record = |file: &TempFile, role| {
        let header = RecordHeader::new(role, "session");
        let config = RecordConfig::default();
        Recording::create(&file.0, &config, &header, Arc::new(SystemClock), None).expect("create")
    };
    let server_recording = record(&server_file, CaptureRole::Server);
    let client_recording = record(&client_file, CaptureRole::Client);

    let config = NetConfig::default();
    let certificate =
        rcgen::generate_simple_self_signed(vec!["sixm".to_owned()]).expect("certificate");
    let identity = ServerIdentity::from_der(
        certificate.cert.der().to_vec(),
        certificate.signing_key.serialize_der(),
    );
    let mut listener = QuinnTransport::server(config.clone(), identity)
        .expect("server")
        .with_recorder(server_recording.handle())
        .listen("127.0.0.1:0".parse().expect("loopback"))
        .await
        .expect("listen");
    let addr = listener.local_addr().expect("address");
    let client = QuinnTransport::client(config.clone(), Arc::new(AnyCertificate))
        .expect("client")
        .with_recorder(client_recording.handle());
    let registry = Mutex::new(SessionRegistry::new(
        config,
        Box::new(DevAuth::default()),
        Box::new(OpenPolicy),
        Arc::new(SystemClock),
    ));

    let hello = Hello {
        protocol: PROTOCOL,
        bitcode: PINNED_BITCODE_WIRE,
        client_version: 1,
        game_build_timestamp: 0,
        game_build_hash: 0,
        dev_name: Some("bot-1".to_owned()),
        ticket: None,
    };
    let settings = ServerSettings::default();
    let limit = Duration::from_secs(5);
    let session = async {
        let (server, client) = tokio::join!(
            async {
                let conn = listener.accept().await.expect("accept");
                accept(&conn, &registry, &settings, || Tick(1))
                    .await
                    .expect("admitted");
                conn
            },
            async {
                let conn = client.connect(addr, alpn()).await.expect("connect");
                join(&conn, &hello, limit).await.expect("joined");
                conn
            }
        );
        client.send_datagram(b"update").expect("send");
        assert_eq!(
            server.recv_datagram().await.expect("update").as_slice(),
            b"update"
        );
        server.send_datagram(b"snapshot").expect("send");
        assert_eq!(
            client.recv_datagram().await.expect("snapshot").as_slice(),
            b"snapshot"
        );
    };
    tokio::time::timeout(limit, session).await.expect("bounded");
    assert_eq!(server_recording.finish().dropped, 0);
    assert_eq!(client_recording.finish().dropped, 0);

    let server = frames(&server_file, CaptureRole::Server);
    let client = frames(&client_file, CaptureRole::Client);
    let kinds: Vec<RecordKind> = client.iter().map(|(_, kind, _)| *kind).collect();
    assert_eq!(
        kinds,
        [
            RecordKind::StreamOut,
            RecordKind::StreamIn,
            RecordKind::DatagramOut,
            RecordKind::DatagramIn,
        ]
    );
    assert_eq!(client[0].2, hello.encode().expect("hello"));
    assert!(matches!(
        read_control(&client[1].2),
        Ok(ControlMessage::Welcome(_))
    ));
    let mirrored: Vec<_> = server
        .into_iter()
        .map(|(connection, kind, payload)| {
            let kind = match kind {
                RecordKind::StreamIn => RecordKind::StreamOut,
                RecordKind::StreamOut => RecordKind::StreamIn,
                RecordKind::DatagramIn => RecordKind::DatagramOut,
                RecordKind::DatagramOut => RecordKind::DatagramIn,
                other => other,
            };
            (connection, kind, payload)
        })
        .collect();
    assert_eq!(mirrored, client);
}
