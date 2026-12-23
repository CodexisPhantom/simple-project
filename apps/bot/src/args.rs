//! The command line of the bot.

use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use sixm_net::record::DEFAULT_MAX_MB;
use sixm_net::sim::SimConfig;
use sixm_proto::{PROTOCOL, ProtocolVersion};
use sixm_telemetry::loadtest::Plan;
use sixm_world::MAX_ENTITIES;

use crate::capture::MAX_NAME;
use crate::scenario::{Scenario, events};

pub const USAGE: &str = "\
usage: sixm-bot --server <addr> [--scenario idle|walk|join_leave|vehicle_roundtrip|d1|cheats|events]
                [--bots <n>] [--duration <n>s|<n>m] [--name <name>] [--out <dir>]
                [--position-log <path>] [--observer-log <path>]
                [--record <path>] [--record-max-mb <n>]
                [--rtt-ms <n>] [--loss <part>] [--seed <n>] [--protocol <major>.<minor>]
       sixm-bot --replay <path> [--allow-inexact]
       sixm-bot --load-test <sixm-server> --out <dir> [--start <n>] [--add <n>] [--bots <n>]
                [--step <n>s|<n>m] [--settle <n>s] [--break-after <n>s]
                [--scenario load_step|load_spot] [--events <n>] [--seed <n>] [--profile <label>]
                [--max-tick-us <n>] [--max-client-bytes-per-s <n>] [--max-rss-mb <n>]
                [--force-overload]

  --server         address of the server, such as 127.0.0.1:30210
  --scenario       what the bots do (default: idle):
                     walk               around a block
                     join_leave         the first leaves and comes back 20 times, the last time
                                        after 35 s; the others stay and see it. A server takes
                                        10 connections a minute, so give it a --duration of 4s
                                        at least
                     vehicle_roundtrip  every two share a car that the server has: one drives, and
                                        stops for the other to get in and out
                     d1                 the exit test: two share a car, the others walk, and the
                                        sixth leaves and comes back
                     cheats             the first walks; the second floods the server, which ends
                                        its session after 20 s, the third sends an old update
                                        again and again, and the fourth leaps. Needs a --duration
                                        of 30s at least
                     events             all send net events to the resource echo of the server
                                        (apps/bot/tests/echo): the first two as many as they may,
                                        the third far too many, and the fourth garbage; the server
                                        ends the sessions of these two
  --bots           how many (default: 1; 2 for join_leave and vehicle_roundtrip;
                   6 for d1; 4 for cheats and events)
  --duration       how long one stays each time, in seconds or minutes (default: 60s)
  --name           its name on a developer-mode server (default: bot-<process id>); of several bots,
                   -1, -2 and so on are added to it
  --out            directory for all that a run leaves; each bot gets a directory in it, with its
                   position logs, its recording, metrics.jsonl and summary.json
  --position-log   file for where its ped was on each tick
  --observer-log   file for where it saw the others on each tick
  --record         file for everything the bot receives and sends
  --record-max-mb  largest size of that file, in MB (default: 256)
  --rtt-ms         simulated round trip to the server, in ms (default: 0)
  --loss           part of the datagrams lost in each direction, from 0 to 1 (default: 0); d1 and
                   cheats have 100 ms and 0.01 when neither is given
  --seed           decides which ones: the same seed loses the same (default: 0)
  --protocol       the protocol version it claims to speak, to see it refused
  --replay         plays a recorded run again without a server, compares what the bot sends, and
                   writes <path>.digest: a hash of what the bot knew, every 30 ticks
  --allow-inexact  also plays a recording that is not complete, and only counts the differences

A load test (docs/plan/performance.md, \"M9 method\") starts the server program it is given, with
a config and five resources of its own in <dir>/server, and adds bots in steps until a budget stays
broken. Against a release server:
  cargo build --release -p sixm-server -p sixm-bot
  target/release/sixm-bot --load-test target/release/sixm-server --out run --profile \"my machine\"

  --out            gets summary.json (a row per step, and who measured what), metrics.jsonl (a
                   line per second) and server/ (config, resources and logs)
  --start, --add   bots of the first step, and of each one after it (default: 8 and 8)
  --bots           bots of the last step (default: 2000)
  --step           how long a step is measured (default: 2m; at least 4s)
  --settle         from the last join of a step to its measurement (default: 5s)
  --break-after    how long a budget has to stay broken (default: 30s)
  --scenario       load_step (default): the bots spread over the map; load_spot: all stay together
  --events         events a second of each bot, to `echo` of the server (default: 2; at most 64)
  --seed           turns where the bots of load_step go (default: 0)
  --profile        names the machine in summary.json
  --max-tick-us, --max-client-bytes-per-s, --max-rss-mb
                   the ceilings (default: 16600, 20480 and 8192)
  --force-overload a bandwidth ceiling of 0, to see a run end

with the `spike` feature: sixm-bot --spike-listen <addr> | --spike-probe <addr>

exit code: 0 when every bot stayed for the whole duration (and those that the server has to end did not), or did what it did in the recording; 1
when one did not, or a load test ended before its last step; 2 for a wrong command line; 3 when the recording has another file format, 4 when
it speaks another protocol";

/// What to do.
#[derive(Debug, PartialEq)]
pub enum Mode {
    Help,
    Play(Box<Options>),
    LoadTest(Box<LoadTest>),
    Replay {
        path: PathBuf,
        /// Whether a recording that lacks something will do.
        allows_inexact: bool,
    },
    #[cfg(feature = "spike")]
    SpikeListen(SocketAddr),
    #[cfg(feature = "spike")]
    SpikeProbe(SocketAddr),
}

/// A step-up load test against a server that the driver starts.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadTest {
    /// The server program.
    pub server: PathBuf,
    pub out: PathBuf,
    pub plan: Plan,
    pub scenario: Scenario,
    pub events: u32,
    pub seed: u64,
    /// Names the machine in the report.
    pub profile: String,
}

/// One player, or several that do the same scenario.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub server: SocketAddr,
    pub scenario: Scenario,
    /// How many there are.
    pub bots: u8,
    /// Which of them this is, from 0 on. A load test has more than a byte counts.
    pub part: u16,
    /// Of a scenario of a load test: events a second, and what turns where the bots go.
    pub events: u32,
    pub seed: u64,
    /// Where everything goes that a run leaves.
    pub out: Option<PathBuf>,
    pub duration: Duration,
    pub name: String,
    pub position_log: Option<PathBuf>,
    pub observer_log: Option<PathBuf>,
    pub record: Option<PathBuf>,
    /// Size cap of the recording, in MB.
    pub record_max_mb: u64,
    pub link: SimConfig,
    pub protocol: ProtocolVersion,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            server: SocketAddr::from(([127, 0, 0, 1], 0)),
            scenario: Scenario::Idle,
            bots: 1,
            part: 0,
            events: 2,
            seed: 0,
            out: None,
            duration: Duration::from_secs(60),
            name: format!("bot-{}", std::process::id()),
            position_log: None,
            observer_log: None,
            record: None,
            record_max_mb: DEFAULT_MAX_MB,
            link: SimConfig::symmetric(Duration::ZERO, 0.0, 0),
            protocol: PROTOCOL,
        }
    }
}

impl Options {
    /// Each bot of the run, with its own name, link and files.
    pub fn each(&self) -> Vec<Self> {
        (0..self.bots).map(|part| self.of(part.into())).collect()
    }

    fn of(&self, part: u16) -> Self {
        let mut bot = Self {
            part,
            ..self.clone()
        };
        if self.bots > 1 {
            bot.name = format!("{}-{}", self.name, part + 1);
        }
        // Otherwise all lose the same datagrams.
        bot.link.seed = self.link.seed.wrapping_add(u64::from(part));
        bot.out = self.out.as_ref().map(|out| out.join(&bot.name));
        if let Some(out) = &bot.out {
            bot.position_log = Some(out.join("owner.plog"));
            bot.observer_log = Some(out.join("observer.plog"));
            bot.record = Some(out.join("capture.sixmrec"));
        }
        bot
    }

    /// Checks what one flag alone does not tell.
    fn check(&self) -> Result<(), String> {
        let files = [&self.position_log, &self.observer_log, &self.record];
        let has_files = files.iter().any(|file| file.is_some());
        if self.scenario.is_load() && (self.record.is_some() || self.out.is_some()) {
            return Err(format!("`{}` cannot be recorded", self.scenario));
        }
        if has_files && self.bots > 1 {
            return Err("several bots need --out, and not a file each".to_owned());
        }
        if has_files && self.out.is_some() {
            return Err("--out already has the position logs and the recording".to_owned());
        }
        // Several bots differ in what comes after the name.
        let longest = MAX_NAME - if self.bots > 1 { "-100".len() } else { 0 };
        if (self.record.is_some() || self.out.is_some()) && self.name.len() > longest {
            return Err(format!(
                "a recording needs a --name of at most {longest} bytes"
            ));
        }
        let is_plain = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
        if self.out.is_some() && !self.name.chars().all(is_plain) {
            return Err(
                "--out needs a --name of letters, digits, - and _: it names a directory".to_owned(),
            );
        }
        Ok(())
    }
}

/// `--flag=value` as its two halves, or all of it.
fn split(text: &str) -> (&str, Option<OsString>) {
    match text.split_once('=') {
        Some((flag, value)) => (flag, Some(OsString::from(value))),
        None => (text, None),
    }
}

/// The command line of `--load-test`, which has flags of its own.
fn load_test(args: Vec<OsString>) -> Result<Mode, String> {
    let (mut server, mut out) = (None, None);
    let mut test = LoadTest {
        server: PathBuf::new(),
        out: PathBuf::new(),
        plan: Plan::default(),
        scenario: Scenario::LoadStep,
        events: 2,
        seed: 0,
        profile: "unnamed".to_owned(),
    };
    let mut is_forced = false;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy().into_owned();
        let (flag, inline) = split(&text);
        let mut value = || {
            inline
                .clone()
                .or_else(|| args.next())
                .filter(|value| !value.is_empty())
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        let players = |value: OsString| {
            number(flag, &value, |&players: &u32| {
                (1..=MAX_ENTITIES as u32).contains(&players)
            })
        };
        let time = |value: OsString| duration(flag, &value.to_string_lossy());
        let any = |value: OsString| number(flag, &value, |_: &u64| true);
        match flag {
            "--help" | "-h" => return Ok(Mode::Help),
            "--load-test" => server = Some(PathBuf::from(value()?)),
            "--out" => out = Some(PathBuf::from(value()?)),
            "--start" => test.plan.start = players(value()?)?,
            "--add" => test.plan.add = players(value()?)?,
            "--bots" => test.plan.max = players(value()?)?,
            "--step" => test.plan.step = time(value()?)?,
            "--settle" => test.plan.settle = time(value()?)?,
            "--break-after" => test.plan.break_after = time(value()?)?,
            "--scenario" => test.scenario = value()?.to_string_lossy().parse()?,
            "--events" => {
                test.events = number(flag, &value()?, |&events| events <= events::RATE)?;
            }
            "--seed" => test.seed = any(value()?)?,
            "--profile" => test.profile = value()?.to_string_lossy().into_owned(),
            "--max-tick-us" => test.plan.ceilings.tick_p99_us = any(value()?)?,
            "--max-client-bytes-per-s" => test.plan.ceilings.client_bytes_per_s = any(value()?)?,
            "--max-rss-mb" => test.plan.ceilings.rss_mb = any(value()?)?,
            "--force-overload" => is_forced = true,
            _ => return Err(format!("unknown argument of a load test: {text}")),
        }
    }
    test.server = server.ok_or("--load-test needs the server program")?;
    test.out = out.ok_or("--load-test needs --out")?;
    if !test.scenario.is_load() {
        return Err("--load-test runs load_step or load_spot".to_owned());
    }
    // Fewer ticks than this, and the p99 of a step is its longest one.
    if test.plan.step < Duration::from_secs(4) {
        return Err("--step is at least 4s".to_owned());
    }
    if is_forced {
        test.plan.ceilings.client_bytes_per_s = 0;
    }
    Ok(Mode::LoadTest(Box::new(test)))
}

/// Parses the arguments after the program name. Both `--flag value` and `--flag=value` work.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Mode, String> {
    let args: Vec<_> = args.into_iter().collect();
    if args
        .iter()
        .any(|arg| split(&arg.to_string_lossy()).0 == "--load-test")
    {
        return load_test(args);
    }
    let mut server = None;
    let mut options = Options::default();
    let (mut bots, mut rtt, mut loss, mut seed) = (None, None, None, 0);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy().into_owned();
        let (flag, inline) = split(&text);
        if matches!(flag, "--help" | "-h") {
            return Ok(Mode::Help);
        }
        let mut value = || {
            inline
                .clone()
                .or_else(|| args.next())
                .filter(|value| !value.is_empty())
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag {
            "--server" => server = Some(address(flag, &value()?)?),
            "--scenario" => options.scenario = value()?.to_string_lossy().parse()?,
            "--duration" => options.duration = duration(flag, &value()?.to_string_lossy())?,
            "--name" => options.name = value()?.to_string_lossy().into_owned(),
            "--bots" => bots = Some(number(flag, &value()?, |bots| (1..=100).contains(bots))?),
            "--out" => options.out = Some(PathBuf::from(value()?)),
            "--position-log" => options.position_log = Some(PathBuf::from(value()?)),
            "--observer-log" => options.observer_log = Some(PathBuf::from(value()?)),
            "--record" => options.record = Some(PathBuf::from(value()?)),
            "--record-max-mb" => {
                options.record_max_mb = number(flag, &value()?, |&megabytes| megabytes > 0)?;
            }
            "--rtt-ms" => rtt = Some(number(flag, &value()?, |&ms| ms <= 10_000)?),
            "--loss" => loss = Some(number(flag, &value()?, |part| (0.0..=1.0).contains(part))?),
            "--seed" => seed = number(flag, &value()?, |_| true)?,
            "--protocol" => options.protocol = protocol(&value()?.to_string_lossy())?,
            "--replay" => {
                let path = PathBuf::from(value()?);
                let mut next = args.next();
                let allows_inexact = next.as_ref().is_some_and(|it| it == "--allow-inexact");
                if allows_inexact {
                    next = args.next();
                }
                return alone(flag, next).map(|()| Mode::Replay {
                    path,
                    allows_inexact,
                });
            }
            #[cfg(feature = "spike")]
            "--spike-listen" | "--spike-probe" => {
                let at = address(flag, &value()?)?;
                let mode = match flag {
                    "--spike-listen" => Mode::SpikeListen(at),
                    _ => Mode::SpikeProbe(at),
                };
                return alone(flag, args.next()).map(|()| mode);
            }
            _ => return Err(format!("unknown argument: {text}")),
        }
    }
    options.server = server.ok_or("--server is missing")?;
    options.seed = seed;
    options.bots = bots.unwrap_or(options.scenario.bots());
    options.link = match (rtt, loss) {
        (None, None) => options.scenario.link(seed),
        (rtt, loss) => {
            let rtt = Duration::from_millis(rtt.unwrap_or(0));
            SimConfig::symmetric(rtt, loss.unwrap_or(0.0), seed)
        }
    };
    options.check()?;
    Ok(Mode::Play(Box::new(options)))
}

fn alone(flag: &str, next: Option<OsString>) -> Result<(), String> {
    match next {
        None => Ok(()),
        Some(_) => Err(format!("{flag} goes alone")),
    }
}

fn number<T: FromStr>(
    flag: &str,
    value: &OsString,
    is_allowed: impl Fn(&T) -> bool,
) -> Result<T, String> {
    let value = value.to_string_lossy();
    let number = value.parse().ok().filter(is_allowed);
    number.ok_or_else(|| format!("{flag} cannot be `{value}`"))
}

fn protocol(value: &str) -> Result<ProtocolVersion, String> {
    value
        .split_once('.')
        .and_then(|(major, minor)| {
            let (major, minor) = (major.parse().ok()?, minor.parse().ok()?);
            Some(ProtocolVersion { major, minor })
        })
        .ok_or_else(|| format!("--protocol needs a version such as {PROTOCOL}, got `{value}`"))
}

fn address(flag: &str, value: &OsString) -> Result<SocketAddr, String> {
    let value = value.to_string_lossy();
    value
        .parse()
        .map_err(|error| format!("{flag}: invalid address `{value}`: {error}"))
}

fn duration(flag: &str, value: &str) -> Result<Duration, String> {
    let (number, unit) = match value.strip_suffix('m') {
        Some(minutes) => (minutes, 60),
        None => (value.strip_suffix('s').unwrap_or(value), 1),
    };
    let seconds = number.parse::<u32>().ok().filter(|&number| number > 0);
    seconds
        .map(|number| Duration::from_secs(u64::from(number) * unit))
        .ok_or_else(|| format!("{flag} needs seconds or minutes, such as 60s, got `{value}`"))
}

#[cfg(test)]
mod tests {
    use sixm_net::sim::LinkConfig;

    use super::*;

    fn run(args: &[&str]) -> Result<Mode, String> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn a_player_is_described_in_full() {
        let both = [
            "--server=127.0.0.1:30210",
            "--scenario",
            "walk",
            "--duration=2m",
            "--name",
            "ann",
            "--position-log",
            "a.plog",
            "--observer-log=b.plog",
            "--record=a.sixmrec",
            "--record-max-mb",
            "5",
            "--rtt-ms=100",
            "--loss=0.01",
            "--seed=7",
            "--protocol=0.9",
        ];
        let expected = Options {
            server: "127.0.0.1:30210".parse().expect("address"),
            scenario: Scenario::Walk,
            bots: 1,
            part: 0,
            events: 2,
            seed: 7,
            out: None,
            duration: Duration::from_secs(120),
            name: "ann".to_owned(),
            position_log: Some(PathBuf::from("a.plog")),
            observer_log: Some(PathBuf::from("b.plog")),
            record: Some(PathBuf::from("a.sixmrec")),
            record_max_mb: 5,
            link: SimConfig::exit_run(7),
            protocol: ProtocolVersion { major: 0, minor: 9 },
        };
        assert_eq!(run(&both), Ok(Mode::Play(Box::new(expected))));

        let Ok(Mode::Play(options)) = run(&["--server", "[::1]:1", "--duration", "5"]) else {
            panic!("the rest has defaults");
        };
        assert_eq!(options.scenario, Scenario::Idle);
        assert_eq!(options.duration, Duration::from_secs(5));
        assert!(options.name.starts_with("bot-"));
        assert_eq!((options.record, options.record_max_mb), (None, 256));
        assert_eq!(options.link.down, LinkConfig::default());
        assert_eq!(options.protocol, PROTOCOL);
    }

    #[test]
    fn a_wrong_command_line_is_refused() {
        assert_eq!(
            run(&["--bogus", "-h"]),
            Err("unknown argument: --bogus".to_owned())
        );
        assert_eq!(run(&["-h"]), Ok(Mode::Help));
        let replay = |allows_inexact| Mode::Replay {
            path: PathBuf::from("a.sixmrec"),
            allows_inexact,
        };
        assert_eq!(run(&["--replay", "a.sixmrec"]), Ok(replay(false)));
        let inexact = run(&["--replay", "a.sixmrec", "--allow-inexact"]);
        assert_eq!(inexact, Ok(replay(true)));
        let long = "n".repeat(MAX_NAME + 1);
        for wrong in [
            &[][..],
            &["--server"],
            &["--server", "localhost"],
            &["--server=1.1.1.1:1", "--scenario=fly"],
            &["--server=1.1.1.1:1", "--duration=0s"],
            &["--server=1.1.1.1:1", "--duration=long"],
            &["--server=1.1.1.1:1", "--record-max-mb=0"],
            &["--server=1.1.1.1:1", "--record=a", "--name", &long],
            &["--server=1.1.1.1:1", "--loss=1.1"],
            &["--server=1.1.1.1:1", "--loss=NaN"],
            &["--server=1.1.1.1:1", "--rtt-ms=-1"],
            &["--server=1.1.1.1:1", "--protocol=2"],
            &["--server=1.1.1.1:1", "--bots=0"],
            &["--server=1.1.1.1:1", "--bots=101"],
            &["--server=1.1.1.1:1", "--scenario=d1", "--position-log=a"],
            &["--server=1.1.1.1:1", "--bots=2", "--record=a"],
            &["--server=1.1.1.1:1", "--out=a", "--observer-log=b"],
            &["--server=1.1.1.1:1", "--out=a", "--name=../b"],
            &["--server=1.1.1.1:1", "--allow-inexact"],
            &["--replay"],
            &["--replay", "a", "--allow-inexact", "--allow-inexact"],
            &["--replay", "a", "--server=1.1.1.1:1"],
        ] {
            assert!(run(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn several_bots_have_a_name_a_link_and_a_directory_each() {
        let args = ["--server=1.1.1.1:1", "--scenario=d1", "--name=ann"];
        let Ok(Mode::Play(options)) = run(&[&args[..], &["--out=run", "--seed=7"]].concat()) else {
            panic!("a valid command line");
        };
        let bots = options.each();
        assert_eq!(bots.len(), 6);
        let last = &bots[5];
        assert_eq!((last.name.as_str(), last.part), ("ann-6", 5));
        assert_eq!(last.link, SimConfig::exit_run(12));
        let dir = PathBuf::from("run").join("ann-6");
        assert_eq!(last.record, Some(dir.join("capture.sixmrec")));
        assert_eq!(last.out, Some(dir));

        let Ok(Mode::Play(options)) = run(&[&args[..], &["--rtt-ms=0", "--bots=1"]].concat())
        else {
            panic!("a valid command line");
        };
        assert_eq!(options.link.down, LinkConfig::default());
        assert_eq!(options.each(), [*options]);
    }

    #[test]
    fn a_load_test_has_flags_of_its_own() {
        let Ok(Mode::LoadTest(test)) = run(&["--load-test=server", "--out", "run"]) else {
            panic!("a valid command line");
        };
        assert_eq!(test.plan, Plan::default());
        assert_eq!((test.scenario, test.events), (Scenario::LoadStep, 2));

        let Ok(Mode::LoadTest(test)) = run(&[
            "--out=run",
            "--load-test",
            "server",
            "--start=32",
            "--add=64",
            "--bots=512",
            "--step=2m",
            "--scenario=load_spot",
            "--max-rss-mb=100",
            "--force-overload",
        ]) else {
            panic!("a valid command line");
        };
        let plan = test.plan;
        assert_eq!((plan.start, plan.add, plan.max), (32, 64, 512));
        assert_eq!(plan.step, Duration::from_secs(120));
        assert_eq!(
            (plan.ceilings.client_bytes_per_s, plan.ceilings.rss_mb),
            (0, 100)
        );
        for wrong in [
            &["--load-test=server"][..],
            &["--load-test", "--out=run"],
            &["--load-test=server", "--out=run", "--step=3s"],
            &["--load-test=server", "--out=run", "--bots=2049"],
            &["--load-test=server", "--out=run", "--events=65"],
            &["--load-test=server", "--out=run", "--scenario=walk"],
            &["--load-test=server", "--out=run", "--server=1.1.1.1:1"],
            &["--server=1.1.1.1:1", "--scenario=load_step", "--out=run"],
        ] {
            assert!(run(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn spike_flags_need_the_feature() {
        let probe = run(&["--spike-probe", "127.0.0.1:1"]);
        #[cfg(feature = "spike")]
        {
            let address = "127.0.0.1:1".parse().expect("address");
            assert_eq!(probe, Ok(Mode::SpikeProbe(address)));
            assert!(run(&["--spike-listen"]).is_err());
            assert!(run(&["--spike-listen", "127.0.0.1:1", "--server"]).is_err());
        }
        #[cfg(not(feature = "spike"))]
        assert!(probe.is_err());
    }
}
