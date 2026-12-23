//! A recorded session played back through the pipeline that made it.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sixm_common::Tick;
use sixm_net::handshake::{ServerSettings, accept, join};
use sixm_net::record::format::HEADER_BYTES;
use sixm_net::record::{
    CaptureRole, Divergence, RecordConfig, RecordError, RecordHeader, RecordKind, RecordReader,
    Recording, Replay, ReplayOutcome, Step,
};
use sixm_net::{
    AdmissionMode, AdmissionPolicy, CertificateVerifier, Closed, ConnectionLike, DevAuth,
    NetConfig, NetError, QuinnConnection, QuinnTransport, Rejection, ServerIdentity,
    SessionRegistry, Stream, Transport, VerifiedIdentity,
};
use sixm_proto::{Hello, PINNED_BITCODE_WIRE, PROTOCOL, alpn};
use sixm_telemetry::{Clock, VirtualClock};

/// 60 s at 30 Hz.
const TICKS: u32 = 1_800;
const TICK_US: i64 = 33_333;
const LIMIT: Duration = Duration::from_secs(30);

/// A recording file that is removed at the end of the test.
struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str) -> Self {
        let file = format!("sixm-replay-{}-{name}.sixmrec", std::process::id());
        Self(std::env::temp_dir().join(file))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).ok();
    }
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

/// The client pipeline under test: it answers every snapshot with an update that depends on the
/// snapshot, on what came before and on the clock. It runs unchanged live and in a replay.
struct Bot<C> {
    conn: C,
    _control: Stream,
    clock: Arc<VirtualClock>,
    state: u64,
    updates: u32,
    /// Flips one bit of this update, as a changed encoder would.
    flipped: Option<u32>,
}

impl<C: ConnectionLike> Bot<C> {
    async fn join<T: Transport<Conn = C>>(
        transport: &T,
        addr: std::net::SocketAddr,
        name: &str,
        clock: Arc<VirtualClock>,
        flipped: Option<u32>,
    ) -> Self {
        let conn = transport.connect(addr, alpn()).await.expect("connect");
        let hello = Hello {
            protocol: PROTOCOL,
            bitcode: PINNED_BITCODE_WIRE,
            client_version: 1,
            game_build_timestamp: 0,
            game_build_hash: 0,
            dev_name: Some(name.to_owned()),
            ticket: None,
        };
        let joined = join(&conn, &hello, LIMIT).await.expect("joined");
        Self {
            conn,
            _control: joined.stream,
            clock,
            state: 0,
            updates: 0,
            flipped,
        }
    }

    /// Handles one snapshot and returns it.
    async fn frame(&mut self) -> Vec<u8> {
        let snapshot = self.conn.recv_datagram().await.expect("snapshot");
        for byte in snapshot.as_slice() {
            self.state = self.state.wrapping_mul(31).wrapping_add(u64::from(*byte));
        }
        let mut update = [0u8; 20];
        update[..4].copy_from_slice(&self.updates.to_le_bytes());
        update[4..12].copy_from_slice(&self.clock.monotonic_us().0.to_le_bytes());
        update[12..].copy_from_slice(&self.state.to_le_bytes());
        if self.flipped == Some(self.updates) {
            update[13] ^= 1;
        }
        self.updates += 1;
        self.conn.send_datagram(&update).expect("send");
        snapshot.as_slice().to_vec()
    }
}

/// Records a session of two bots, one minute long on the virtual clock, as the first bot saw it.
async fn record(file: &TempFile) {
    let clock = Arc::new(VirtualClock::default());
    let recording = Recording::create(
        &file.0,
        &RecordConfig::default(),
        &RecordHeader::new(CaptureRole::Client, "bot-1"),
        Arc::clone(&clock) as Arc<dyn Clock>,
        None,
    )
    .expect("create");
    let config = NetConfig::default();
    let certificate =
        rcgen::generate_simple_self_signed(vec!["sixm".to_owned()]).expect("certificate");
    let identity = ServerIdentity::from_der(
        certificate.cert.der().to_vec(),
        certificate.signing_key.serialize_der(),
    );
    let mut listener = QuinnTransport::server(config.clone(), identity)
        .expect("server")
        .listen("127.0.0.1:0".parse().expect("loopback"))
        .await
        .expect("listen");
    let addr = listener.local_addr().expect("address");
    let registry = Mutex::new(SessionRegistry::new(
        config.clone(),
        Box::new(DevAuth::default()),
        Box::new(OpenPolicy),
        Arc::clone(&clock) as Arc<dyn Clock>,
    ));
    let settings = ServerSettings::default();
    let client = || QuinnTransport::client(config.clone(), Arc::new(AnyCertificate));
    let recorded = client().expect("client").with_recorder(recording.handle());

    let mut admit = async || {
        let conn = listener.accept().await.expect("accept");
        let admitted = accept(&conn, &registry, &settings, || Tick(0)).await;
        (conn, admitted.expect("admitted"))
    };
    let ((one, _one), mut bot) = tokio::join!(
        admit(),
        Bot::join(&recorded, addr, "bot-1", Arc::clone(&clock), None)
    );
    let other = client().expect("client");
    let ((two, _two), mut other) = tokio::join!(
        admit(),
        Bot::join(&other, addr, "bot-2", Arc::clone(&clock), None)
    );

    let mut seen = [Vec::new(), Vec::new()];
    for tick in 1..=TICKS {
        clock.advance(TICK_US);
        recording.handle().set_tick(tick);
        // Each bot is sent what the other did last.
        let snapshot = |tick: u32, other: &[u8]| [&tick.to_le_bytes(), other].concat();
        let send = |conn: &QuinnConnection, bytes: &[u8]| conn.send_datagram(bytes).expect("send");
        send(&one, &snapshot(tick, &seen[1]));
        send(&two, &snapshot(tick, &seen[0]));
        bot.frame().await;
        other.frame().await;
        seen[0] = one
            .recv_datagram()
            .await
            .expect("update")
            .as_slice()
            .to_vec();
        seen[1] = two
            .recv_datagram()
            .await
            .expect("update")
            .as_slice()
            .to_vec();
    }
    let summary = recording.finish();
    assert!(summary.flags.is_empty(), "{summary:?}");
}

/// Everything one replay showed.
#[derive(Debug, PartialEq, Eq)]
struct Played {
    outcome: ReplayOutcome,
    steps: Vec<Step>,
    snapshots: Vec<Vec<u8>>,
}

/// Replays `file` through the pipeline. A frozen clock never moves.
async fn play(file: &TempFile, flipped: Option<u32>, frozen: bool) -> Played {
    let mut replay = Replay::open(&file.0).expect("a complete client recording");
    let transport = replay.transport();
    let clock = Arc::new(VirtualClock::default());
    let addr = "127.0.0.1:1".parse().expect("address");

    // The answer to the hello comes first, and the join waits for it.
    let mut steps = vec![replay.step().expect("the welcome")];
    let mut bot = Bot::join(&transport, addr, "bot-1", Arc::clone(&clock), flipped).await;
    let mut snapshots = Vec::new();
    while let Some(step) = replay.step() {
        if !frozen {
            clock.advance(step.elapsed_us);
        }
        assert_eq!(step.kind, RecordKind::DatagramIn);
        steps.push(step);
        snapshots.push(bot.frame().await);
    }
    Played {
        outcome: replay.finish(),
        steps,
        snapshots,
    }
}

/// The inbound frames of the file, as `play` should see them.
fn inbound(file: &TempFile) -> Vec<(u32, u64, RecordKind, Vec<u8>)> {
    let mut reader = RecordReader::open(&file.0).expect("valid recording");
    let mut frames = Vec::new();
    while let Some(frame) = reader.next_frame().expect("valid frame") {
        if matches!(frame.kind, RecordKind::DatagramIn | RecordKind::StreamIn) {
            frames.push((
                frame.tick,
                frame.time_us,
                frame.kind,
                frame.payload.to_vec(),
            ));
        }
    }
    frames
}

#[tokio::test]
async fn an_unchanged_pipeline_replays_without_a_divergence() {
    let file = TempFile::new("unchanged");
    tokio::time::timeout(LIMIT, record(&file))
        .await
        .expect("recorded in time");

    let played = play(&file, None, false).await;
    assert_eq!(played.outcome.first, None);
    assert_eq!(played.outcome.divergences, 0);
    // The hello and the updates; the welcome and the snapshots.
    assert_eq!(played.outcome.produced, u64::from(TICKS) + 1);
    assert_eq!(played.outcome.delivered, u64::from(TICKS) + 1);

    let expected = inbound(&file);
    assert_eq!(played.steps.len(), expected.len());
    for (step, (tick, time_us, kind, _)) in played.steps.iter().zip(&expected) {
        assert_eq!(
            (step.tick, step.time_us, step.kind),
            (*tick, *time_us, *kind)
        );
    }
    assert_eq!(played.steps.last().map(|step| step.tick), Some(TICKS));
    let payloads: Vec<_> = expected.into_iter().skip(1).map(|frame| frame.3).collect();
    assert_eq!(played.snapshots, payloads);

    assert_eq!(play(&file, None, false).await, played, "a second replay");
}

#[tokio::test]
async fn one_flipped_bit_is_located_and_the_replay_completes() {
    let file = TempFile::new("flipped");
    record(&file).await;
    let unchanged = play(&file, None, false).await;
    let changed = play(&file, Some(899), false).await;
    // Update 899 answers the snapshot of tick 900.
    let divergence = Divergence {
        tick: 900,
        kind: RecordKind::DatagramOut,
        offset: 13,
        recorded_len: Some(20),
        produced_len: Some(20),
    };
    assert_eq!(changed.outcome.first, Some(divergence));
    assert_eq!(
        divergence.to_string(),
        "tick 900, DatagramOut: byte 13 differs (20 bytes recorded, 20 sent)"
    );
    assert_eq!(changed.outcome.divergences, 1);
    assert_eq!(changed.outcome.delivered, unchanged.outcome.delivered);
    assert_ne!(
        changed.outcome.output_digest,
        unchanged.outcome.output_digest
    );
    assert_eq!(play(&file, Some(899), false).await, changed);
}

#[tokio::test]
async fn the_driver_owns_the_time_of_the_pipeline() {
    let file = TempFile::new("clock");
    record(&file).await;
    // Frozen: every update holds another time than recorded, and always the same one.
    let frozen = play(&file, None, true).await;
    assert_eq!(frozen.outcome.divergences, u64::from(TICKS));
    assert_eq!(frozen.outcome.first.map(|first| first.offset), Some(4));
    for _ in 1..10 {
        assert_eq!(play(&file, None, true).await, frozen);
    }
    // The recorded steps are those of the clock that was recorded.
    let steps = play(&file, None, false).await.steps;
    assert!(steps[1..].iter().all(|step| step.elapsed_us == TICK_US));
}

/// A small recording written by hand: the pipeline is the test itself.
fn write(name: &str, role: CaptureRole, records: &[(RecordKind, &[u8])]) -> TempFile {
    let file = TempFile::new(name);
    let recording = Recording::create(
        &file.0,
        &RecordConfig::default(),
        &RecordHeader::new(role, name),
        Arc::new(VirtualClock::default()),
        None,
    )
    .expect("create");
    let connection = recording.handle().connection();
    for (kind, payload) in records {
        connection.record(*kind, payload);
    }
    recording.finish();
    file
}

#[tokio::test]
async fn missing_and_extra_records_are_divergences() {
    let sent: [(RecordKind, &[u8]); 2] = [
        (RecordKind::DatagramOut, b"one"),
        (RecordKind::DatagramOut, b"two"),
    ];
    let file = write("counts", CaptureRole::Client, &sent);
    let addr = "127.0.0.1:1".parse().expect("address");
    let play = async |payloads: &[&[u8]]| {
        let mut replay = Replay::open(&file.0).expect("replay");
        let conn = replay.transport().connect(addr, alpn()).await;
        let conn = conn.expect("connect");
        assert_eq!(conn.remote_address(), addr);
        for payload in payloads {
            conn.send_datagram(payload).expect("send");
        }
        assert_eq!(replay.step(), None);
        assert!(matches!(conn.closed().await, Closed::Lost(_)));
        assert!(conn.recv_datagram().await.is_err());
        let more = replay.transport().connect(addr, alpn()).await;
        assert!(matches!(more, Err(NetError::Transport(_))));
        replay.finish()
    };
    let lengths = |outcome: ReplayOutcome| {
        let first = outcome.first.expect("a divergence");
        (outcome.divergences, first.recorded_len, first.produced_len)
    };
    assert_eq!(play(&[b"one", b"two"]).await.divergences, 0);
    assert_eq!(lengths(play(&[b"one"]).await), (1, Some(3), None));
    let extra = play(&[b"one", b"two", b"three"]).await;
    assert_eq!(lengths(extra), (1, None, Some(5)));
    // A payload that only got longer differs where the recorded one ends.
    let longer = play(&[b"one!", b"two"]).await;
    assert_eq!(longer.first.map(|first| first.offset), Some(3));
}

#[test]
fn recordings_that_cannot_be_replayed_are_refused() {
    let server = write("role", CaptureRole::Server, &[]);
    assert!(matches!(
        Replay::open(&server.0),
        Err(RecordError::ServerCapture)
    ));

    let file = write(
        "patched",
        CaptureRole::Client,
        &[(RecordKind::DatagramIn, b"abc")],
    );
    let good = std::fs::read(&file.0).expect("read back");
    let refusal = |bytes: &[u8]| {
        std::fs::write(&file.0, bytes).expect("write");
        Replay::open(&file.0).err().expect("refused")
    };
    // Another protocol is refused on the header, before the garbage behind it.
    let mut other = good.clone();
    other[12] ^= 0x40;
    other.truncate(HEADER_BYTES);
    other.extend([0xff; 7]);
    let error = refusal(&other);
    assert_eq!(error.exit_code(), 4);
    assert!(
        error.to_string().starts_with("recording speaks protocol "),
        "{error}"
    );

    // The first frame is the marker: its payload is a kind byte, then the connection number.
    let mut marker = good.clone();
    marker[HEADER_BYTES + 16 + 1..][..4].fill(0xff);
    assert_eq!(
        refusal(&marker).to_string(),
        format!("invalid connection number at byte {HEADER_BYTES}")
    );

    for flag in [1, 2, 4] {
        let mut incomplete = good.clone();
        incomplete[10] = flag;
        assert!(matches!(
            refusal(&incomplete),
            RecordError::Incomplete { .. }
        ));
    }
    assert!(matches!(
        refusal(&good[..good.len() - 1]),
        RecordError::Truncated { .. }
    ));
}
