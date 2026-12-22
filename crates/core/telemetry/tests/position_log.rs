//! Position log format, writer, reader and compare acceptance tests.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sixm_telemetry::position_log::{
    self, BuildId, ClockSample, EntityKind, EventKind, EventSample, GapSide, PeerId,
    PositionLogHeader, PositionLogReader, PositionLogWriter, Record, Sample, SampleFlags,
    SampleRole, SessionId, Thresholds, format, read_position_log,
};

const GOLDEN: &[u8] = include_bytes!("fixtures/position_log_golden.plog");

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        let unique = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let path = std::env::temp_dir().join(format!(
            "sixm-position-log-{name}-{}-{nanos}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn golden_header() -> PositionLogHeader {
    PositionLogHeader {
        role: SampleRole::Owner,
        protocol_version: 7,
        tick_rate_hz: 30,
        game_build: Some(BuildId {
            pe_timestamp: 0x1234_5678,
            image_hash: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
        }),
        first_tick: 1000,
        session: SessionId(42),
        peer: PeerId(3),
        start_unix_ms: 1_767_225_600_000,
        label: "owner-golden".to_owned(),
    }
}

fn golden_sample() -> Sample {
    Sample {
        tick: 1000,
        entity_index: 12,
        entity_generation: 3,
        flags: SampleFlags::VEHICLE | SampleFlags::IN_VEHICLE | SampleFlags::OWNER_IS_SELF,
        seat: 0,
        position: [1.5, -2.25, 0.5],
        heading_rad: std::f32::consts::FRAC_PI_2,
        speed_mps: 8.0,
    }
}

fn golden_event() -> EventSample {
    EventSample {
        event: EventKind::JoinVisible,
        tick: 999,
        entity_index: 12,
        entity_generation: 3,
        other_peer: 9,
    }
}

fn golden_clock() -> ClockSample {
    ClockSample {
        tick: 1000,
        offset_us: -1250,
        rtt_us: 4200,
        uncertainty_us: 1500,
        local_monotonic_us: 123_456_789,
    }
}

fn header(role: SampleRole, session: u64, peer: u16) -> PositionLogHeader {
    PositionLogHeader {
        role,
        protocol_version: 7,
        tick_rate_hz: 30,
        game_build: None,
        first_tick: 0,
        session: SessionId(session),
        peer: PeerId(peer),
        start_unix_ms: 0,
        label: role.as_str().to_owned(),
    }
}

fn foot_sample(tick: u32, entity_index: u32, flags: SampleFlags, position: [f32; 3]) -> Sample {
    Sample {
        tick,
        entity_index,
        entity_generation: 1,
        flags,
        seat: 255,
        position,
        heading_rad: 0.0,
        speed_mps: 0.0,
    }
}

fn write_log(path: &Path, header: PositionLogHeader, records: &[Record]) -> PositionLogReader {
    let writer = PositionLogWriter::create(path, header).expect("create position log");
    for record in records {
        match *record {
            Record::Sample(sample) => writer.sample(&sample),
            Record::Event(event) => writer.event(&event),
            Record::Clock(clock) => writer.clock(&clock),
        }
    }
    let stats = writer.finish().expect("finish position log");
    assert_eq!(stats.dropped, 0, "test log must not drop records");
    read_position_log(path).expect("read position log")
}

fn write_bytes(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).expect("write test file");
}

#[test]
fn header_and_record_sizes_and_golden_byte_round_trip() {
    assert_eq!(std::mem::size_of::<format::HeaderBytes>(), 128);
    assert_eq!(format::HEADER_SIZE, 128);
    assert_eq!(std::mem::size_of::<format::RecordBytes>(), 32);
    assert_eq!(format::RECORD_SIZE, 32);
    assert_eq!(GOLDEN.len(), 128 + 3 * 32);

    let header = golden_header();
    let sample = golden_sample();
    let event = golden_event();
    let clock = golden_clock();

    let encoded_header = format::encode_header(&header);
    let encoded_sample = format::encode_sample(&sample);
    let encoded_event = format::encode_event(&event);
    let encoded_clock = format::encode_clock(&clock);

    assert_eq!(&encoded_header[..], &GOLDEN[0..128]);
    assert_eq!(&encoded_sample[..], &GOLDEN[128..160]);
    assert_eq!(&encoded_event[..], &GOLDEN[160..192]);
    assert_eq!(&encoded_clock[..], &GOLDEN[192..224]);
    assert_eq!(
        format::encode_record(&Record::Sample(sample)),
        encoded_sample
    );
    assert_eq!(format::encode_record(&Record::Event(event)), encoded_event);
    assert_eq!(format::encode_record(&Record::Clock(clock)), encoded_clock);

    let decoded_header = format::decode_header(GOLDEN).expect("decode golden header");
    assert_eq!(decoded_header, header);
    assert_eq!(format::encode_header(&decoded_header)[..], GOLDEN[0..128]);

    let decoded_sample = match format::decode_record(&GOLDEN[128..160], 128).expect("sample") {
        Record::Sample(sample) => sample,
        other => panic!("expected sample, got {other:?}"),
    };
    assert_eq!(decoded_sample.tick, sample.tick);
    assert_eq!(decoded_sample.entity_index, sample.entity_index);
    assert_eq!(decoded_sample.entity_generation, sample.entity_generation);
    assert_eq!(decoded_sample.flags, sample.flags);
    assert_eq!(decoded_sample.seat, sample.seat);
    assert_eq!(decoded_sample.position, sample.position);
    assert!((decoded_sample.heading_rad - sample.heading_rad).abs() < 1e-5);
    assert!((decoded_sample.speed_mps - sample.speed_mps).abs() < 1e-5);
    assert_eq!(
        format::encode_record(&Record::Sample(decoded_sample))[..],
        GOLDEN[128..160]
    );

    let decoded_event = match format::decode_record(&GOLDEN[160..192], 160).expect("event") {
        Record::Event(event) => event,
        other => panic!("expected event, got {other:?}"),
    };
    assert_eq!(decoded_event, event);
    assert_eq!(
        format::encode_record(&Record::Event(decoded_event))[..],
        GOLDEN[160..192]
    );

    let decoded_clock = match format::decode_record(&GOLDEN[192..224], 192).expect("clock") {
        Record::Clock(clock) => clock,
        other => panic!("expected clock, got {other:?}"),
    };
    assert_eq!(decoded_clock, clock);
    assert_eq!(
        format::encode_record(&Record::Clock(decoded_clock))[..],
        GOLDEN[192..224]
    );
}

#[test]
fn reader_rejects_bad_magic_unknown_version_and_truncated_record_with_offset() {
    let temp = TempDir::new("reject");

    let mut bad_magic = GOLDEN.to_vec();
    bad_magic[0] = b'X';
    let path = temp.join("bad-magic.plog");
    write_bytes(&path, &bad_magic);
    let message = read_position_log(&path)
        .expect_err("bad magic must be rejected")
        .to_string();
    assert!(message.contains("magic"), "{message}");
    assert!(message.contains("byte offset 0"), "{message}");

    let mut unknown_version = GOLDEN.to_vec();
    unknown_version[8..10].copy_from_slice(&2u16.to_le_bytes());
    let path = temp.join("unknown-version.plog");
    write_bytes(&path, &unknown_version);
    let message = read_position_log(&path)
        .expect_err("unknown version must be rejected")
        .to_string();
    assert!(message.contains("format version 2"), "{message}");
    assert!(message.contains("byte offset 8"), "{message}");

    let unknown_kind = {
        let mut bytes = GOLDEN.to_vec();
        bytes[128] = 99;
        bytes
    };
    let path = temp.join("unknown-kind.plog");
    write_bytes(&path, &unknown_kind);
    let message = read_position_log(&path)
        .expect_err("unknown record kind must be rejected")
        .to_string();
    assert!(message.contains("record kind 99"), "{message}");
    assert!(message.contains("byte offset 128"), "{message}");

    // Header plus one record missing its final byte.
    let path = temp.join("short-record.plog");
    write_bytes(&path, &GOLDEN[..128 + 31]);
    let message = read_position_log(&path)
        .expect_err("short record must be rejected")
        .to_string();
    assert!(message.contains("byte offset 128"), "{message}");
    assert!(message.contains("expected 32 bytes"), "{message}");
    assert!(message.contains("found 31"), "{message}");

    // Full file minus one byte: the tail record starts at offset 192.
    let path = temp.join("short-tail.plog");
    write_bytes(&path, &GOLDEN[..GOLDEN.len() - 1]);
    let message = read_position_log(&path)
        .expect_err("truncated tail must be rejected")
        .to_string();
    assert!(message.contains("byte offset 192"), "{message}");
    assert!(message.contains("found 31"), "{message}");

    // Every prefix that is not a whole header or a whole record is rejected
    // without panicking.
    let path = temp.join("prefix.plog");
    for length in 0..GOLDEN.len() {
        write_bytes(&path, &GOLDEN[..length]);
        let result = read_position_log(&path);
        if length >= format::HEADER_SIZE
            && (length - format::HEADER_SIZE).is_multiple_of(format::RECORD_SIZE)
        {
            let reader = result.expect("a whole header plus whole records is valid");
            assert_eq!(
                reader.records().len(),
                (length - format::HEADER_SIZE) / format::RECORD_SIZE
            );
            continue;
        }
        let error = result.expect_err("partial header or partial record must be rejected");
        assert!(
            error.to_string().contains("byte offset"),
            "prefix {length}: {error}"
        );
    }
}

#[test]
fn writer_reader_round_trip_sixty_second_owner_log() {
    let temp = TempDir::new("round-trip");
    let path = temp.join("position-owner.plog");
    let header = PositionLogHeader {
        role: SampleRole::Owner,
        protocol_version: 7,
        tick_rate_hz: 30,
        game_build: None,
        first_tick: 5000,
        session: SessionId(9),
        peer: PeerId(1),
        start_unix_ms: 1_767_225_600_000,
        label: "bot".to_owned(),
    };
    let writer = PositionLogWriter::create(&path, header.clone()).expect("create writer");
    writer.event(&EventSample {
        event: EventKind::OwnSpawnDone,
        tick: 5000,
        entity_index: 7,
        entity_generation: 1,
        other_peer: 0,
    });
    let mut pushed = 1u64;
    for offset in 0..1_800u32 {
        let tick = 5000 + offset;
        writer.sample(&Sample {
            tick,
            entity_index: 7,
            entity_generation: 1,
            flags: SampleFlags::OWNER_IS_SELF,
            seat: 255,
            position: [offset as f32 * 0.1, 0.0, 0.0],
            heading_rad: 0.0,
            speed_mps: 1.0,
        });
        pushed += 1;
        if offset.is_multiple_of(31) {
            writer.clock(&ClockSample {
                tick,
                offset_us: 12,
                rtt_us: 40,
                uncertainty_us: 1_000,
                local_monotonic_us: u64::from(offset) * 33_333,
            });
            pushed += 1;
        }
        // Simulate the 30 Hz pacing of a real session so the bounded ring
        // never fills in a tight loop.
        if offset % 128 == 127 {
            while writer.stats().written < pushed {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    let stats = writer.finish().expect("finish writer");
    assert_eq!(stats.dropped, 0);
    assert_eq!(stats.write_errors, 0);
    assert_eq!(stats.written, 1_800 + 1 + 59);
    assert_eq!(
        stats.bytes,
        (format::HEADER_SIZE + stats.written as usize * format::RECORD_SIZE) as u64
    );
    assert_eq!(
        fs::metadata(&path).expect("log metadata").len(),
        stats.bytes
    );

    let reader = read_position_log(&path).expect("read log");
    assert_eq!(reader.header(), &header);
    let samples: Vec<&Sample> = reader.samples().collect();
    assert_eq!(samples.len(), 1_800);
    assert_eq!(samples.first().expect("first sample").tick, 5000);
    assert_eq!(samples.last().expect("last sample").tick, 5000 + 1_799);
    assert_eq!(reader.events().count(), 1);
    assert_eq!(reader.clocks().count(), 59);
}

#[test]
fn compare_quantiles_reports_gap_without_interpolation() {
    let temp = TempDir::new("compare-gap");
    let owner_records: Vec<Record> = (0..100u32)
        .map(|tick| {
            Record::Sample(foot_sample(
                tick,
                1,
                SampleFlags::OWNER_IS_SELF,
                [0.0, 0.0, 0.0],
            ))
        })
        .collect();
    let observer_records: Vec<Record> = (0..100u32)
        .filter(|tick| *tick != 49)
        .map(|tick| {
            Record::Sample(foot_sample(
                tick,
                1,
                SampleFlags::default(),
                [tick as f32 * 0.01, 0.0, 0.0],
            ))
        })
        .collect();

    let owner = write_log(
        &temp.join("position-owner.plog"),
        header(SampleRole::Owner, 5, 1),
        &owner_records,
    );
    let observer = write_log(
        &temp.join("position-observer.plog"),
        header(SampleRole::Observer, 5, 2),
        &observer_records,
    );

    let comparison =
        position_log::compare(&owner, &[observer], Thresholds::default()).expect("compare");
    assert_eq!(comparison.matched, 99);
    assert_eq!(comparison.gaps, 1);
    assert_eq!(comparison.per_entity.len(), 1);
    let error = &comparison.per_entity[0];
    assert_eq!(error.kind, EntityKind::Foot);
    assert_eq!(error.count, 100);
    assert_eq!(error.matched, 99);
    assert_eq!(error.gaps, 1);

    let mut expected: Vec<f64> = (0..100u32)
        .filter(|tick| *tick != 49)
        .map(|tick| f64::from(tick as f32 * 0.01))
        .collect();
    expected.sort_by(f64::total_cmp);
    let expected_mean = expected.iter().sum::<f64>() / expected.len() as f64;
    // 99 matched samples: nearest-rank p50 is rank ceil(0.5 * 99) = 50.
    let expected_p50 = expected[49];
    let expected_p99 = expected[98];
    let expected_max = expected[98];
    assert!((error.mean - expected_mean).abs() < 1e-6);
    assert!(
        (error.p50 - expected_p50).abs() <= 0.01 + 1e-6,
        "p50 {} vs {}",
        error.p50,
        expected_p50
    );
    assert!(
        (error.p99 - expected_p99).abs() <= 0.01 + 1e-6,
        "p99 {} vs {}",
        error.p99,
        expected_p99
    );
    assert!(
        (error.max - expected_max).abs() <= 0.01 + 1e-6,
        "max {} vs {}",
        error.max,
        expected_max
    );
    assert_eq!(error.vertical_mean, 0.0);
    assert_eq!(error.vertical_max, 0.0);
    assert_eq!(error.worst.len(), 20);
    assert_eq!(error.worst[0].tick, 99);
    assert!(error.worst.iter().all(|sample| sample.tick != 49));

    assert_eq!(comparison.gap_details.len(), 1);
    let gap = comparison.gap_details[0];
    assert_eq!(gap.tick, 49);
    assert_eq!(gap.entity_index, 1);
    assert_eq!(gap.entity_generation, 1);
    assert_eq!(gap.observer_peer, 2);
    assert_eq!(gap.side, GapSide::ObserverMissing);

    let expected_violations = expected.iter().filter(|error| **error > 0.5).count();
    assert_eq!(comparison.violations.len(), expected_violations);
    assert!(
        comparison
            .violations
            .iter()
            .all(|violation| !format!("{violation}").contains("tick=49 "))
    );
}

#[test]
fn compare_grace_window_excludes_exactly_two_second_windows_and_prints_ticks() {
    let temp = TempDir::new("compare-grace");
    let mut owner_records = Vec::new();
    let mut observer_records = Vec::new();

    owner_records.push(Record::Event(EventSample {
        event: EventKind::OwnSpawnDone,
        tick: 100,
        entity_index: 1,
        entity_generation: 1,
        other_peer: 0,
    }));
    owner_records.push(Record::Event(EventSample {
        event: EventKind::OwnershipGained,
        tick: 300,
        entity_index: 1,
        entity_generation: 1,
        other_peer: 0,
    }));
    for tick in 90..=380u32 {
        owner_records.push(Record::Sample(foot_sample(
            tick,
            1,
            SampleFlags::OWNER_IS_SELF,
            [0.0, 0.0, 0.0],
        )));
        observer_records.push(Record::Sample(foot_sample(
            tick,
            1,
            SampleFlags::default(),
            [0.0, 0.0, 0.0],
        )));
    }
    for tick in 100..=159u32 {
        owner_records.push(Record::Sample(foot_sample(
            tick,
            2,
            SampleFlags::OWNER_IS_SELF,
            [0.0, 0.0, 0.0],
        )));
        observer_records.push(Record::Sample(foot_sample(
            tick,
            2,
            SampleFlags::default(),
            [0.0, 0.0, 0.0],
        )));
    }

    let owner = write_log(
        &temp.join("position-owner.plog"),
        header(SampleRole::Owner, 6, 1),
        &owner_records,
    );
    let observer = write_log(
        &temp.join("position-observer.plog"),
        header(SampleRole::Observer, 6, 2),
        &observer_records,
    );

    let comparison =
        position_log::compare(&owner, &[observer], Thresholds::default()).expect("compare");
    assert_eq!(comparison.matched, 231);
    assert_eq!(comparison.gaps, 0);
    assert_eq!(comparison.exclusions.len(), 120);
    assert!(
        comparison
            .exclusions
            .iter()
            .all(|exclusion| exclusion.entity_index == 1 && exclusion.entity_generation == 1)
    );

    let first_window: Vec<u32> = (100..160).collect();
    let second_window: Vec<u32> = (300..360).collect();
    let expected_ticks: Vec<u32> = first_window
        .iter()
        .chain(second_window.iter())
        .copied()
        .collect();
    let actual_ticks: Vec<u32> = comparison
        .exclusions
        .iter()
        .map(|exclusion| exclusion.tick)
        .collect();
    assert_eq!(actual_ticks, expected_ticks);

    for exclusion in &comparison.exclusions {
        let expected_reason = if exclusion.tick < 200 {
            EventKind::OwnSpawnDone
        } else {
            EventKind::OwnershipGained
        };
        assert_eq!(exclusion.event, expected_reason);
        assert_eq!(
            exclusion.event_tick,
            if exclusion.tick < 200 { 100 } else { 300 }
        );
    }

    let printed = format!("{comparison}");
    let excluded_lines: Vec<&str> = printed
        .lines()
        .filter(|line| line.starts_with("excluded "))
        .collect();
    assert_eq!(excluded_lines.len(), 120);
    for tick in &expected_ticks {
        let prefix = format!("excluded tick={tick} ");
        assert!(
            excluded_lines.iter().any(|line| line.starts_with(&prefix)),
            "missing printed exclusion for tick {tick}"
        );
    }
    for tick in [99u32, 160, 299, 360] {
        let prefix = format!("excluded tick={tick} ");
        assert!(
            !excluded_lines.iter().any(|line| line.starts_with(&prefix)),
            "tick {tick} must not be excluded"
        );
    }
    assert!(excluded_lines.iter().any(
        |line| line.starts_with("excluded tick=100 ") && line.contains("reason=own_spawn_done")
    ));
    assert!(
        excluded_lines
            .iter()
            .any(|line| line.starts_with("excluded tick=300 ")
                && line.contains("reason=ownership_gained"))
    );
}

#[test]
fn compare_pairs_by_session_id_and_warns_instead_of_refusing() {
    let temp = TempDir::new("compare-pairing");
    let owner_header = PositionLogHeader {
        game_build: Some(BuildId {
            pe_timestamp: 100,
            image_hash: [1; 12],
        }),
        ..header(SampleRole::Owner, 11, 1)
    };
    let observer_header = PositionLogHeader {
        protocol_version: 9,
        game_build: Some(BuildId {
            pe_timestamp: 200,
            image_hash: [2; 12],
        }),
        ..header(SampleRole::Observer, 11, 2)
    };
    let other_session_header = PositionLogHeader {
        game_build: owner_header.game_build,
        ..header(SampleRole::Observer, 12, 3)
    };

    let record = |position: [f32; 3]| {
        vec![Record::Sample(foot_sample(
            0,
            1,
            SampleFlags::OWNER_IS_SELF,
            position,
        ))]
    };
    let owner = write_log(
        &temp.join("owner.plog"),
        owner_header,
        &record([0.0, 0.0, 0.0]),
    );
    let observer = write_log(
        &temp.join("observer.plog"),
        observer_header,
        &[Record::Sample(foot_sample(
            0,
            1,
            SampleFlags::default(),
            [0.1, 0.0, 0.0],
        ))],
    );
    let other_session = write_log(
        &temp.join("other-session.plog"),
        other_session_header,
        &[Record::Sample(foot_sample(
            0,
            1,
            SampleFlags::default(),
            [50.0, 0.0, 0.0],
        ))],
    );

    let comparison =
        position_log::compare(&owner, &[observer, other_session], Thresholds::default())
            .expect("compare");
    assert_eq!(comparison.matched, 1);
    assert_eq!(comparison.gaps, 0);
    assert!((comparison.per_entity[0].max - 0.1).abs() < 1e-6);
    assert!(comparison.violations.is_empty());
    assert_eq!(comparison.warnings.len(), 2);
    assert!(comparison.warnings.iter().any(|warning| {
        warning.contains("protocol version differs")
            && warning.contains("owner peer 1 speaks 7")
            && warning.contains("observer peer 2 speaks 9")
    }));
    assert!(
        comparison
            .warnings
            .iter()
            .any(|warning| warning.contains("game build differs"))
    );
    assert!(
        comparison
            .warnings
            .iter()
            .all(|warning| !warning.contains("observer peer 3"))
    );
    assert_eq!(
        Thresholds::default(),
        Thresholds {
            foot_m: 0.5,
            vehicle_m: 2.0,
            join_ticks: 60,
            grace_ticks: 60,
        }
    );
}

#[test]
fn compare_gap_is_a_missing_owner_tick_and_kinds_are_apart() {
    let temp = TempDir::new("compare-vehicle");
    let mut owner_records = Vec::new();
    let mut observer_records = Vec::new();
    for tick in 0..=2u32 {
        owner_records.push(Record::Sample(foot_sample(
            tick,
            1,
            SampleFlags::OWNER_IS_SELF,
            [0.0, 0.0, 0.0],
        )));
        observer_records.push(Record::Sample(foot_sample(
            tick,
            1,
            SampleFlags::default(),
            [0.1, 0.0, 0.0],
        )));
        owner_records.push(Record::Sample(foot_sample(
            tick,
            2,
            SampleFlags::OWNER_IS_SELF | SampleFlags::VEHICLE,
            [0.0, 0.0, 0.0],
        )));
        observer_records.push(Record::Sample(foot_sample(
            tick,
            2,
            SampleFlags::VEHICLE,
            [1.5, 0.0, 0.0],
        )));
    }
    observer_records.push(Record::Sample(foot_sample(
        0,
        3,
        SampleFlags::default(),
        [0.0, 0.0, 0.0],
    )));

    let owner = write_log(
        &temp.join("owner.plog"),
        header(SampleRole::Owner, 14, 1),
        &owner_records,
    );
    let observer = write_log(
        &temp.join("observer.plog"),
        header(SampleRole::Observer, 14, 2),
        &observer_records,
    );
    let comparison =
        position_log::compare(&owner, &[observer], Thresholds::default()).expect("compare");

    assert_eq!(comparison.per_entity.len(), 2);
    let foot = &comparison.per_entity[0];
    assert_eq!(foot.kind, EntityKind::Foot);
    assert_eq!(foot.matched, 3);
    assert_eq!(foot.gaps, 1);
    let vehicle = &comparison.per_entity[1];
    assert_eq!(vehicle.kind, EntityKind::Vehicle);
    assert_eq!(vehicle.matched, 3);
    assert_eq!(vehicle.gaps, 0);
    assert!((vehicle.max - 1.5).abs() < 1e-6);
    assert_eq!(comparison.matched, 6);
    assert_eq!(comparison.gaps, 1);
    assert!(comparison.violations.is_empty());

    assert_eq!(comparison.gap_details.len(), 1);
    let gap = comparison.gap_details[0];
    assert_eq!(gap.tick, 0);
    assert_eq!(gap.entity_index, 3);
    assert_eq!(gap.entity_generation, 1);
    assert_eq!(gap.side, GapSide::OwnerMissing);
}

#[test]
fn compare_thresholds_hold_for_a_single_sample() {
    let temp = TempDir::new("compare-thresholds");
    let car = SampleFlags::VEHICLE;
    for (flags, x, violations) in [
        (SampleFlags::default(), 0.49, 0),
        (SampleFlags::default(), 0.51, 1),
        (car, 1.99, 0),
        (car, 2.01, 1),
    ] {
        let log = |role: SampleRole, peer, x| {
            // The one tick is among others that match.
            let samples = (0..100).map(|tick| {
                let x = if tick == 50 { x } else { 0.0 };
                Record::Sample(foot_sample(tick, 1, flags, [x, 0.0, 0.0]))
            });
            let path = temp.join(role.as_str());
            write_log(&path, header(role, 14, peer), &samples.collect::<Vec<_>>())
        };
        let owner = log(SampleRole::Owner, 1, 0.0);
        let observer = log(SampleRole::Observer, 2, x);
        let comparison =
            position_log::compare(&owner, &[observer], Thresholds::default()).expect("compare");
        assert_eq!(comparison.violations.len(), violations, "{x} m");
    }
}

/// What exceeds a tick is refused by the exit test, which reads the number here.
#[test]
fn compare_clock_gives_the_worst_uncertainty() {
    let temp = TempDir::new("compare-clock");
    let clock = |tick, uncertainty_us| {
        Record::Clock(ClockSample {
            tick,
            uncertainty_us,
            ..golden_clock()
        })
    };
    let owner = write_log(&temp.join("owner"), header(SampleRole::Owner, 14, 1), &[]);
    let observer = write_log(
        &temp.join("observer"),
        header(SampleRole::Observer, 14, 2),
        &[clock(0, 400), clock(30, 33_334), clock(60, 900)],
    );
    let comparison =
        position_log::compare(&owner, &[observer], Thresholds::default()).expect("compare");
    assert_eq!(comparison.clock_worst_us, 33_334);
    let text = comparison.to_string();
    assert!(text.contains("clock_worst_us=33334"), "{text}");
}

#[test]
fn compare_checks_join_visible_against_own_spawn_done() {
    let temp = TempDir::new("compare-join");
    let owner_header = header(SampleRole::Owner, 13, 1);
    let owner = write_log(
        &temp.join("owner.plog"),
        owner_header,
        &[
            Record::Event(EventSample {
                event: EventKind::OwnSpawnDone,
                tick: 100,
                entity_index: 1,
                entity_generation: 1,
                other_peer: 0,
            }),
            Record::Event(EventSample {
                event: EventKind::OwnSpawnDone,
                tick: 500,
                entity_index: 2,
                entity_generation: 1,
                other_peer: 0,
            }),
        ],
    );
    let observer = write_log(
        &temp.join("observer.plog"),
        header(SampleRole::Observer, 13, 2),
        &[
            Record::Event(EventSample {
                event: EventKind::JoinVisible,
                tick: 140,
                entity_index: 1,
                entity_generation: 1,
                other_peer: 1,
            }),
            Record::Event(EventSample {
                event: EventKind::JoinVisible,
                tick: 590,
                entity_index: 2,
                entity_generation: 1,
                other_peer: 1,
            }),
        ],
    );

    let comparison =
        position_log::compare(&owner, &[observer], Thresholds::default()).expect("compare");
    assert_eq!(comparison.join.len(), 2);
    assert_eq!(comparison.join[0].owner_tick, 100);
    assert_eq!(comparison.join[0].observer_tick, 140);
    assert_eq!(comparison.join[0].delta_ticks, 40);
    assert!(comparison.join[0].within);
    assert_eq!(comparison.join[1].delta_ticks, 90);
    assert!(!comparison.join[1].within);
    assert_eq!(comparison.violations.len(), 1);
    assert!(matches!(
        comparison.violations[0],
        sixm_telemetry::position_log::Violation::Join { .. }
    ));
}

#[test]
fn compare_non_finite_position_triggers_violation() {
    let temp = TempDir::new("compare-nan");
    let owner = write_log(
        &temp.join("owner.plog"),
        header(SampleRole::Owner, 15, 1),
        &[Record::Sample(foot_sample(
            0,
            1,
            SampleFlags::OWNER_IS_SELF,
            [0.0, 0.0, 0.0],
        ))],
    );
    let observer = write_log(
        &temp.join("observer.plog"),
        header(SampleRole::Observer, 15, 2),
        &[Record::Sample(foot_sample(
            0,
            1,
            SampleFlags::default(),
            [f32::NAN, 0.0, f32::NAN],
        ))],
    );

    let comparison =
        position_log::compare(&owner, &[observer], Thresholds::default()).expect("compare");
    assert_eq!(comparison.matched, 1);
    assert_eq!(comparison.violations.len(), 1);
    match &comparison.violations[0] {
        sixm_telemetry::position_log::Violation::Position {
            tick,
            observer_peer,
            kind,
            error_m,
            threshold_m,
            ..
        } => {
            assert_eq!(*tick, 0);
            assert_eq!(*observer_peer, 2);
            assert_eq!(*kind, EntityKind::Foot);
            assert!(error_m.is_nan());
            assert_eq!(*threshold_m, 0.5);
        }
        other => panic!("expected position violation, got {other:?}"),
    }
    assert!(comparison.per_entity[0].vertical_max.is_nan());
}

#[test]
fn compare_deduplicates_grace_exclusions_across_observers() {
    let temp = TempDir::new("compare-multi-observer-exclusions");
    let mut owner_records = vec![Record::Event(EventSample {
        event: EventKind::OwnSpawnDone,
        tick: 100,
        entity_index: 1,
        entity_generation: 1,
        other_peer: 0,
    })];
    let mut observer_records = Vec::new();
    for tick in 100..160u32 {
        owner_records.push(Record::Sample(foot_sample(
            tick,
            1,
            SampleFlags::OWNER_IS_SELF,
            [0.0, 0.0, 0.0],
        )));
        observer_records.push(Record::Sample(foot_sample(
            tick,
            1,
            SampleFlags::default(),
            [0.0, 0.0, 0.0],
        )));
    }

    let owner = write_log(
        &temp.join("owner.plog"),
        header(SampleRole::Owner, 16, 1),
        &owner_records,
    );
    let observer_a = write_log(
        &temp.join("observer-a.plog"),
        header(SampleRole::Observer, 16, 2),
        &observer_records,
    );
    let observer_b = write_log(
        &temp.join("observer-b.plog"),
        header(SampleRole::Observer, 16, 3),
        &observer_records,
    );

    let comparison =
        position_log::compare(&owner, &[observer_a, observer_b], Thresholds::default())
            .expect("compare");
    assert_eq!(comparison.matched, 0);
    assert_eq!(comparison.gaps, 0);
    assert_eq!(comparison.exclusions.len(), 60);
    let ticks: Vec<u32> = comparison
        .exclusions
        .iter()
        .map(|exclusion| exclusion.tick)
        .collect();
    assert_eq!(ticks, (100..160).collect::<Vec<u32>>());

    let printed = format!("{comparison}");
    assert_eq!(
        printed
            .lines()
            .filter(|line| line.starts_with("excluded "))
            .count(),
        60
    );
}

#[test]
fn compare_join_counts_from_the_start_of_an_observer_that_came_later() {
    let temp = TempDir::new("compare-late-observer");
    let event = |event, tick| {
        Record::Event(EventSample {
            event,
            tick,
            entity_index: 1,
            entity_generation: 1,
            other_peer: 0,
        })
    };
    let owner = write_log(
        &temp.join("owner.plog"),
        header(SampleRole::Owner, 13, 1),
        &[event(EventKind::OwnSpawnDone, 100)],
    );
    for (seen_at, within) in [(1_050, true), (1_061, false)] {
        let observer = write_log(
            &temp.join("observer.plog"),
            PositionLogHeader {
                first_tick: 1_000,
                ..header(SampleRole::Observer, 13, 2)
            },
            &[event(EventKind::JoinVisible, seen_at)],
        );
        let comparison =
            position_log::compare(&owner, &[observer], Thresholds::default()).expect("compare");
        assert_eq!(
            comparison.join.len(),
            1,
            "the owner is found without a peer"
        );
        let join = comparison.join[0];
        assert_eq!(join.delta_ticks, i64::from(seen_at) - 1_000);
        assert_eq!(join.within, within);
    }
}

/// A tick that is missing because of the writer looks like any gap, so no number is given.
#[test]
fn write_error_incomplete() {
    let temp = TempDir::new("incomplete");
    let sample = foot_sample(200, 1, SampleFlags::default(), [0.0; 3]);
    let owner_path = temp.join("owner.plog");
    let owner = write_log(
        &owner_path,
        header(SampleRole::Owner, 13, 1),
        &[Record::Sample(sample)],
    );
    let observer = write_log(
        &temp.join("observer.plog"),
        header(SampleRole::Observer, 13, 2),
        &[Record::Sample(sample)],
    );
    assert_eq!(owner.lost(), 0);
    let observers = [observer];
    position_log::compare(&owner, &observers, Thresholds::default()).expect("both complete");

    let mut bytes = fs::read(&owner_path).expect("read back");
    bytes[60..64].copy_from_slice(&5_u32.to_le_bytes());
    write_bytes(&owner_path, &bytes);
    let owner = read_position_log(&owner_path).expect("still readable");
    let refused = position_log::compare(&owner, &observers, Thresholds::default());
    let error = refused.expect_err("incomplete").to_string();
    assert_eq!(error, "owner log incomplete: peer 1 lost 5 records");
}

/// More than fits the ring, faster than any disk.
#[test]
fn a_writer_that_falls_behind_says_so_in_the_file() {
    let temp = TempDir::new("behind");
    let path = temp.join("owner.plog");
    let writer =
        PositionLogWriter::create(&path, header(SampleRole::Owner, 13, 1)).expect("create");
    let mut sent = 0_u64;
    while writer.dropped() == 0 {
        writer.sample(&foot_sample(
            sent as u32,
            1,
            SampleFlags::default(),
            [0.0; 3],
        ));
        sent += 1;
    }
    let stats = writer.finish().expect("finish");
    let log = read_position_log(&path).expect("readable");
    assert_eq!(u64::from(log.lost()), stats.dropped);
    assert_eq!(log.len() as u64 + stats.dropped, sent);
}
