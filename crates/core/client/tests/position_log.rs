//! What a client writes down for the exit test (observability.md §6).

mod scene;

use std::path::PathBuf;

use scene::{Scene, TICK_US, ped};
use sixm_client_core::{Echoed, LogInfo, ObserverLog, OwnerLog};
use sixm_common::{EntityId, Tick};
use sixm_proto::control::EntityKind;
use sixm_proto::{MAX_DATAGRAM_PAYLOAD, Welcome};
use sixm_sync::EntityState;
use sixm_telemetry::position_log::{
    EventKind, PositionLogReader, SampleFlags, SampleRole, read_position_log,
};
use sixm_telemetry::{Clock, MonotonicUs};

/// A file of its own, removed at the end.
struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str) -> Self {
        let file = format!("sixm-client-{}-{name}.plog", std::process::id());
        Self(std::env::temp_dir().join(file))
    }

    fn read(&self) -> PositionLogReader {
        read_position_log(&self.0).expect("readable")
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn welcome() -> Welcome {
    Welcome {
        session: 7,
        server_tick: 100,
        tick_hz: 30,
        snapshot_hz: 20,
        n_ped: 8,
        n_vehicle: 8,
        interp_delay_ms: 100,
        datagram_cap: MAX_DATAGRAM_PAYLOAD as u16,
        routing_bucket: 0,
    }
}

fn info(welcome: &Welcome) -> LogInfo<'_> {
    LogInfo {
        welcome,
        game_build: None,
        label: "ann",
        start_unix_ms: 0,
    }
}

/// The game shows what was three ticks ago, and that is the tick of the sample: an entity at 30 m/s
/// is not 3 m off.
#[test]
fn observer_sample_tick_is_the_tick_that_is_shown() {
    let file = TempFile::new("observer");
    let mut scene = Scene::new();
    let mut log = ObserverLog::create(&file.0, &info(&welcome())).expect("a file");
    let walker = scene.announce(1, EntityKind::Ped);
    for tick in 1..=60_u8 {
        scene.tick(&[(walker, ped(f32::from(tick)))], &[]);
        let now = scene.clock.monotonic_us();
        log.frame(&scene.session, now, Some(90_000));
        let server_tick = scene.session.clock().server_time(now.0).tick;
        for change in scene.changes() {
            log.change(server_tick, change);
        }
    }
    log.finish().expect("written");

    let log = file.read();
    assert_eq!(log.header().role, SampleRole::Observer);
    assert_eq!((log.header().peer.0, log.header().first_tick), (7, 100));
    let samples: Vec<_> = log.samples().collect();
    assert!(samples.len() > 50, "{}", samples.len());
    for pair in samples.windows(2) {
        assert_eq!(pair[1].tick, pair[0].tick + 1, "each tick once");
    }
    for sample in &samples {
        let off = sample.position[0] - sample.tick as f32;
        assert!(off.abs() < 0.05, "{off} m off at {}", sample.tick);
        assert_eq!(sample.flags, SampleFlags::default());
    }
    let last = samples.last().expect("many").tick;
    assert!((56..=57).contains(&last), "{last} is three ticks ago");
    let events: Vec<_> = log.events().map(|event| event.event).collect();
    assert_eq!(events, [EventKind::JoinVisible]);
    let clocks: Vec<_> = log.clocks().collect();
    assert_eq!(clocks.len(), 2, "one per second");
    assert!(clocks.iter().all(|clock| clock.rtt_us == u16::MAX));
    assert!(clocks.iter().all(|clock| clock.uncertainty_us < 1_000));
}

/// The server had the update of input 50 in tick 104 and not in tick 50: an owner that wrote its own
/// tick would be as far off as the way to the server is long.
#[test]
fn owner_samples_have_the_tick_of_the_server() {
    let file = TempFile::new("owner");
    let mut log = OwnerLog::create(&file.0, &info(&welcome())).expect("a file");
    let entity = EntityId::new(3, 1).expect("an id");
    for input in 50..60_u32 {
        let state = EntityState::Ped(ped(input as f32));
        let now = MonotonicUs(i64::from(input) * TICK_US);
        log.sent(Tick(input), now, &[(entity, state)]);
    }
    let mut echo = |tick, input| {
        let now = MonotonicUs((i64::from(input) + 4) * TICK_US);
        let tick = Tick(tick);
        log.echoed(Echoed { tick, input }, now);
    };
    // How long the first was there already is not known.
    echo(103, 49);
    echo(104, 50);
    echo(105, 51);
    // None came in time.
    echo(106, 51);
    echo(107, 53);
    // One that was overtaken, and one after a gap, in which 54 may have come already.
    echo(106, 52);
    echo(109, 54);
    echo(110, 55);
    // An update from before this log.
    echo(111, 7);
    assert_eq!(log.rtt_us(), Some(4 * TICK_US as u32));
    log.finish().expect("written");

    let log = file.read();
    assert_eq!(log.header().role, SampleRole::Owner);
    let samples = log.samples();
    let samples: Vec<_> = samples.map(|it| (it.tick, it.position[0])).collect();
    let expected = [(104, 50.0), (105, 51.0), (107, 53.0), (110, 55.0)];
    assert_eq!(samples, expected);
    assert!(
        log.samples()
            .all(|it| it.flags == SampleFlags::OWNER_IS_SELF)
    );
}
