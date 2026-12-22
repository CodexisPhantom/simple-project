//! `cargo xtask exit-test` as a person runs it: the binary, over position logs made up here.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use sixm_telemetry::position_log::{
    ClockSample, EventKind, EventSample, PeerId, PositionLogHeader, Sample, SampleFlags,
    SampleRole, SessionId, format,
};

const FIRST_TICK: u32 = 1000;
/// Samples of one entity after its two seconds of grace.
const JUDGED: u32 = 200;
const GRACE: u32 = 60;

struct Session(PathBuf);

impl Session {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("sixm-exit-test-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create the session directory");
        Self(dir)
    }

    /// A player that walks, and one that sees it with the given error on each judged tick.
    fn walk(name: &str, error_m: impl Fn(u32) -> f32) -> Self {
        let session = Self::new(name);
        session.write("position-owner.plog", &Log::owner(1).walk(5, |_| 0.0));
        session.write("position-observer.plog", &Log::observer(2).walk(5, error_m));
        session
    }

    fn write(&self, name: &str, log: &Log) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().expect("a parent")).expect("create the directory");
        fs::write(path, log.bytes()).expect("write the log");
    }

    fn run(&self, args: &[&str]) -> Run {
        let dir = self.0.to_str().expect("a path in UTF-8");
        run(&[&["--session", dir], args].concat())
    }

    fn json(&self) -> Value {
        read_json(&self.0.join("exit-test.json"))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Log {
    header: PositionLogHeader,
    records: Vec<[u8; format::RECORD_SIZE]>,
}

impl Log {
    fn new(role: SampleRole, peer: u16) -> Self {
        Self {
            header: PositionLogHeader {
                role,
                protocol_version: 256,
                tick_rate_hz: 30,
                game_build: None,
                first_tick: FIRST_TICK,
                session: SessionId(9),
                peer: PeerId(peer),
                start_unix_ms: 0,
                label: format!("peer-{peer}"),
            },
            records: Vec::new(),
        }
    }

    fn owner(peer: u16) -> Self {
        Self::new(SampleRole::Owner, peer)
    }

    /// An observer whose clock is right to 5 ms.
    fn observer(peer: u16) -> Self {
        Self::new(SampleRole::Observer, peer).clock(5000)
    }

    fn clock(mut self, uncertainty_us: u16) -> Self {
        self.records.push(format::encode_clock(&ClockSample {
            tick: FIRST_TICK,
            offset_us: 0,
            rtt_us: 50_000,
            uncertainty_us,
            local_monotonic_us: 0,
        }));
        self
    }

    fn event(mut self, event: EventKind, tick: u32, entity: u32, other_peer: u64) -> Self {
        self.records.push(format::encode_event(&EventSample {
            event,
            tick,
            entity_index: entity,
            entity_generation: 1,
            other_peer,
        }));
        self
    }

    fn sample(mut self, tick: u32, entity: u32, flags: SampleFlags, error_m: f32) -> Self {
        self.records.push(format::encode_sample(&Sample {
            tick,
            entity_index: entity,
            entity_generation: 1,
            flags,
            seat: 255,
            position: [tick as f32 * 0.25 + error_m, 0.0, 30.0],
            heading_rad: 0.0,
            speed_mps: 7.5,
        }));
        self
    }

    /// The spawn of an entity or, for an observer, the sight of it 10 ticks later; then a sample
    /// on each tick, with the error that `error_m` gives for the ticks after the grace.
    fn walk(self, entity: u32, error_m: impl Fn(u32) -> f32) -> Self {
        let mut log = match self.header.role {
            SampleRole::Owner => self.event(EventKind::OwnSpawnDone, FIRST_TICK, entity, 0),
            SampleRole::Observer => self.event(EventKind::JoinVisible, FIRST_TICK + 10, entity, 1),
        };
        for tick in 0..GRACE + JUDGED {
            let error_m = tick.checked_sub(GRACE).map_or(0.0, &error_m);
            log = log.sample(FIRST_TICK + tick, entity, SampleFlags::default(), error_m);
        }
        log
    }

    fn bytes(&self) -> Vec<u8> {
        let mut bytes = format::encode_header(&self.header).to_vec();
        bytes.extend(self.records.iter().flatten());
        bytes
    }
}

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Run {
    #[track_caller]
    fn passes(&self) {
        assert_eq!(self.code, Some(0), "{}{}", self.stdout, self.stderr);
        assert!(self.stderr.is_empty(), "{}", self.stderr);
    }

    #[track_caller]
    fn fails_with(&self, message: &str) {
        assert_eq!(self.code, Some(1), "{}{}", self.stdout, self.stderr);
        assert!(
            self.stderr.contains(message),
            "no `{message}` in {}",
            self.stderr
        );
    }
}

fn run(args: &[&str]) -> Run {
    let Output {
        status,
        stdout,
        stderr,
    } = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("exit-test")
        .args(args)
        .output()
        .expect("run xtask");
    Run {
        code: status.code(),
        stdout: String::from_utf8(stdout).expect("UTF-8"),
        stderr: String::from_utf8(stderr).expect("UTF-8"),
    }
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).expect("read the report")).expect("JSON")
}

/// One sample in 200 is 0.6 m off: a tail that the 99th percentile does not show.
fn one_far(tick: u32) -> f32 {
    if tick == 150 { 0.6 } else { 0.1 }
}

#[test]
fn exit_test_cli_passes_and_prints_the_table() {
    let run = Session::walk("pass", |_| 0.25).run(&[]);
    run.passes();
    for line in [
        "# D1 exit test: pass",
        "| 2 | 1 | foot | 200 | 200 | 0 | 0.250 | 0.250 | 0.250 | 0.250 | 0.250 | 0.000 | 0.000 |",
        "| 2 | 1 | 1000 | 1010 | 10 | yes |",
        "| 2 | 5000 | 33333 |",
        "## The 20 worst samples (foot)",
        "| 1060 | 2 | 1 | 5:1 | 0.250 | 0.000 |",
        "- peer 2 on peer 1: entity 5:1, 60 samples in ticks 1000 to 1059, after own_spawn_done \
         at 1000",
    ] {
        assert!(run.stdout.contains(line), "no `{line}` in {}", run.stdout);
    }
    assert!(!run.stdout.contains("## Failures"), "{}", run.stdout);
}

#[test]
fn exit_test_cli_strict_refuses_one_sample_that_p99_accepts() {
    let session = Session::walk("tail", one_far);
    let message = "position: peer 2 showed peer 1 (foot) with 1 of 200 samples over 0.5 m, the \
                   worst 0.600 m at tick 1210";
    session.run(&[]).fails_with(message);
    assert_eq!(session.json()["verdict"], "fail");

    let p99 = session.run(&["--report", "p99"]);
    p99.passes();
    assert!(p99.stdout.contains(message), "{}", p99.stdout);
    assert_eq!(session.json()["verdict"], "pass");
}

#[test]
fn exit_test_cli_p99_refuses_more_than_a_tail() {
    let session = Session::walk("p99", |tick| if tick % 20 == 0 { 0.75 } else { 0.1 });
    session
        .run(&["--report", "p99"])
        .fails_with("(foot) with a p99 of 0.750 m, above 0.5 m");
}

#[test]
fn exit_test_cli_histogram_shows_where_the_errors_are() {
    let run = Session::walk("histogram", one_far).run(&["--report", "histogram"]);
    run.passes();
    for line in [
        "| up to 0.500 | 0 | 0.00 % | 99.50 % |",
        "| up to 1.000 | 1 | 0.50 % | 100.00 % |",
        "| above | 0 | 0.00 % | 100.00 % |",
    ] {
        assert!(run.stdout.contains(line), "no `{line}` in {}", run.stdout);
    }
}

#[test]
fn exit_test_cli_judges_a_vehicle_by_its_own_threshold() {
    let drive = |log: Log, error_m| {
        (0..10).fold(log, |log, tick| {
            log.sample(FIRST_TICK + tick, 7, SampleFlags::VEHICLE, error_m)
        })
    };
    let session = Session::new("vehicle");
    session.write("owner.plog", &drive(Log::owner(1), 0.0));
    session.write("observer.plog", &drive(Log::observer(2), 1.5));
    session.run(&[]).passes();
    session.write("observer.plog", &drive(Log::observer(2), 2.5));
    session
        .run(&[])
        .fails_with("(vehicle) with 10 of 10 samples over 2 m, the worst 2.500 m at tick 1000");
}

#[test]
fn exit_test_cli_refuses_a_position_that_is_not_a_number() {
    let session = Session::walk("nan", |tick| if tick == 3 { f32::NAN } else { 0.0 });
    for args in [&[][..], &["--report", "p99"]] {
        session
            .run(args)
            .fails_with("(foot) at a position that is not a number");
    }
}

#[test]
fn exit_test_cli_refuses_an_uncertain_clock() {
    let session = Session::walk("clock", |_| 0.0);
    let path = "position-observer.plog";
    let observer = |uncertainty_us| Log::observer(2).walk(5, |_| 0.0).clock(uncertainty_us);
    session.write(path, &observer(33_333));
    session.run(&[]).passes();
    session.write(path, &observer(33_334));
    session.run(&["--report", "p99"]).fails_with(
        "clock: the ticks of peer 2 are uncertain by up to 33334 us, above one tick (33333 us)",
    );
    let blind = Log::new(SampleRole::Observer, 2).walk(5, |_| 0.0);
    session.write(path, &blind);
    session
        .run(&[])
        .fails_with("clock: peer 2 logged no clock sample");
}

#[test]
fn exit_test_cli_refuses_a_late_join() {
    let session = Session::walk("join", |_| 0.0);
    session.write("position-owner.plog", &Log::owner(1).walk(5, |_| 0.0));
    let mut late = Log::observer(2).event(EventKind::JoinVisible, FIRST_TICK + 61, 5, 1);
    late.records
        .extend(Log::observer(2).walk(5, |_| 0.0).records.split_off(2));
    session.write("position-observer.plog", &late);
    session
        .run(&[])
        .fails_with("join: peer 2 saw peer 1 61 ticks after its spawn, not within 0 to 60");
    session.run(&["--join-ticks", "61"]).passes();
}

#[test]
fn exit_test_cli_takes_other_thresholds_and_says_so() {
    let session = Session::walk("flags", |_| 0.75);
    session.run(&["--vehicle-m", "3"]).fails_with("over 0.5 m");
    let run = session.run(&["--foot-m", "0.75"]);
    run.passes();
    assert!(run.stdout.contains("thresholds 0.75 m on foot"));
    assert!(
        run.stdout
            .contains("- the thresholds are not those of ADR-0001")
    );
    assert_eq!(session.json()["thresholds"]["foot_m"], 0.75);

    // Without the grace, the 60 samples after the spawn count too.
    session
        .run(&["--foot-m", "1", "--grace-ticks", "0"])
        .passes();
    assert_eq!(session.json()["pairings"][0]["kinds"][0]["matched"], 260);
}

/// Three players that all own a ped, two of which log what they see, in directories of their own.
#[test]
fn exit_test_cli_pairs_every_observer_with_every_other_owner() {
    let session = Session::new("pairs");
    let walk = |log: Log, entities: &[u32]| {
        entities
            .iter()
            .fold(log, |log, &entity| log.walk(entity, |_| 0.1))
    };
    session.write("1/owner.plog", &walk(Log::owner(1), &[11]));
    session.write("2/owner.plog", &walk(Log::owner(2), &[12]));
    session.write("3/owner.plog", &walk(Log::owner(3), &[13]));
    session.write("1/observer.plog", &walk(Log::observer(1), &[12, 13]));
    session.write("2/observer.plog", &walk(Log::observer(2), &[11, 13, 99]));
    let mut other = walk(Log::owner(4), &[11]);
    other.header.session = SessionId(10);
    session.write("4/owner.plog", &other);

    let run = session.run(&[]);
    run.passes();
    let warning = "- peer 2 showed entities that no owner logged: 99:1";
    assert!(run.stdout.contains(warning), "{}", run.stdout);
    let json = session.json();
    let pairings: Vec<_> = json["pairings"]
        .as_array()
        .expect("an array")
        .iter()
        .map(|pairing| {
            let kind = &pairing["kinds"][0];
            [
                &pairing["observer_peer"],
                &pairing["owner_peer"],
                &kind["matched"],
                &kind["gaps"],
            ]
            .map(|value| value.as_u64().expect("a number"))
        })
        .collect();
    // An entity of peer 3 is no gap in what peer 2 logged.
    assert_eq!(
        pairings,
        [
            [1, 2, 200, 0],
            [1, 3, 200, 0],
            [2, 1, 200, 0],
            [2, 3, 200, 0]
        ]
    );
}

#[test]
fn exit_test_cli_refuses_a_session_in_which_nothing_matches() {
    let session = Session::walk("nothing", |_| 0.0);
    session.write("position-observer.plog", &Log::observer(2));
    session
        .run(&[])
        .fails_with("no sample of an observer matches one of an owner");
}

#[test]
fn exit_test_cli_names_the_file_and_the_offset_it_cannot_read() {
    let session = Session::walk("unreadable", |_| 0.0);
    let good = Log::observer(2).walk(5, |_| 0.0).bytes();
    let mut magic = good.clone();
    magic[0] = b'?';
    let mut version = good.clone();
    version[8] = 2;
    let long = good.len() - 1;
    let cases = [
        (magic, "bad magic at byte offset 0".to_owned()),
        (
            version,
            "record format 2, this build reads 1 (byte offset 8)".to_owned(),
        ),
        (good[..100].to_vec(), "truncated at byte offset".to_owned()),
        (
            good[..long].to_vec(),
            format!(
                "truncated at byte offset {}",
                good.len() - format::RECORD_SIZE
            ),
        ),
    ];
    for (bytes, message) in cases {
        fs::write(session.0.join("position-observer.plog"), bytes).expect("write");
        let run = session.run(&[]);
        run.fails_with(&message);
        run.fails_with("position-observer.plog: ");
    }
    assert!(!session.0.join("exit-test.json").exists());
}

#[test]
fn exit_test_cli_needs_both_roles_of_one_session() {
    let session = Session::new("roles");
    session
        .run(&[])
        .fails_with("there is no position log (*.plog)");
    session.write("a.plog", &Log::owner(1).walk(5, |_| 0.0));
    session.run(&[]).fails_with(
        "no log has the observer role (byte offset 10 of the header), found a.plog (owner, \
         session 9, peer 1)",
    );
    // What a player sees of itself is no evidence.
    session.write("b.plog", &Log::observer(1).walk(5, |_| 0.0));
    session
        .run(&[])
        .fails_with("no owner and observer of two peers share a session");
}

#[test]
fn exit_test_cli_refuses_arguments_it_does_not_know() {
    for (args, message) in [
        (&[][..], "--session is missing"),
        (&["--session"], "--session needs a value"),
        (&["--session", "x", "--report", "all"], "not `all`"),
        (&["--session", "x", "--foot-m", "-1"], "--foot-m needs"),
        (
            &["--session", "x", "--vehicle-m", "NaN"],
            "--vehicle-m needs",
        ),
        (
            &["--session", "x", "--join-ticks", "1.5"],
            "--join-ticks needs",
        ),
        (
            &["--session", "x", "--strict"],
            "unknown argument `--strict`",
        ),
        (&["--session", "no-such-session"], "no-such-session"),
    ] {
        run(args).fails_with(message);
    }
}

#[test]
fn exit_test_cli_help_names_the_thresholds() {
    let run = run(&["--help"]);
    run.passes();
    for part in ["ADR-0001", "(0.5)", "(2)", "(60, 2 s at 30 Hz)", "(60)"] {
        assert!(run.stdout.contains(part), "no `{part}` in {}", run.stdout);
    }
}

/// The launcher exports the file and the close-out of M4 reads it: the names are a contract.
#[test]
fn exit_test_cli_writes_json_with_a_fixed_set_of_fields() {
    let session = Session::walk("json", |_| 0.25);
    let out = session.0.join("elsewhere.json");
    session
        .run(&["--out", out.to_str().expect("a path in UTF-8")])
        .passes();
    assert!(!session.0.join("exit-test.json").exists());
    let json = read_json(&out);
    let fields = |value: &Value| {
        let object = value.as_object().expect("an object");
        let mut names: Vec<_> = object.keys().cloned().collect();
        names.sort();
        names.join(" ")
    };
    let pairing = &json["pairings"][0];
    let kind = &pairing["kinds"][0];
    for (value, expected) in [
        (
            &json,
            "clocks failures logs pairings report thresholds verdict warnings",
        ),
        (
            &json["thresholds"],
            "foot_m grace_ticks join_ticks vehicle_m",
        ),
        (
            &json["logs"][0],
            "file first_tick label peer protocol_version records role session start_unix_ms \
             tick_rate_hz",
        ),
        (
            &json["clocks"][0],
            "limit_us observer_peer session worst_us",
        ),
        (
            pairing,
            "excluded joins kinds observer_peer owner_peer session",
        ),
        (
            &pairing["joins"][0],
            "delta_ticks observer_tick owner_tick within",
        ),
        (
            kind,
            "count gaps kind matched max_m mean_m p50_m p95_m p99_m vertical_max_m \
             vertical_mean_m worst",
        ),
        (
            &kind["worst"][0],
            "entity_generation entity_index error_m tick vertical_m",
        ),
    ] {
        assert_eq!(fields(value), expected);
    }
    assert_eq!(json["report"], "strict");
    assert_eq!(json["verdict"], "pass");
    assert_eq!(json["logs"][0]["file"], "position-observer.plog");
    assert_eq!(pairing["excluded"], 60);
    assert_eq!(kind["max_m"], 0.25);
}
