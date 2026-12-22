//! The command line of the bot.

use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use sixm_net::record::DEFAULT_MAX_MB;
use sixm_net::sim::SimConfig;
use sixm_proto::{PROTOCOL, ProtocolVersion};

use crate::capture::MAX_NAME;
use crate::scenario::Scenario;

pub const USAGE: &str = "\
usage: sixm-bot --server <addr> [--scenario idle|walk|join_leave] [--duration <n>s|<n>m]
                [--name <name>]
                [--position-log <path>] [--observer-log <path>]
                [--record <path>] [--record-max-mb <n>]
                [--rtt-ms <n>] [--loss <part>] [--seed <n>] [--protocol <major>.<minor>]
       sixm-bot --replay <path>

  --server         address of the server, such as 127.0.0.1:30210
  --scenario       what the player does (default: idle); join_leave leaves twice and comes back
                   after 5 s and after 35 s
  --duration       how long it stays each time, in seconds or minutes (default: 60s)
  --name           its name on a developer-mode server (default: bot-<process id>)
  --position-log   file for where its ped was on each tick
  --observer-log   file for where it saw the others on each tick
  --record         file for everything the bot receives and sends
  --record-max-mb  largest size of that file, in MB (default: 256)
  --rtt-ms         simulated round trip to the server, in ms (default: 0)
  --loss           part of the datagrams lost in each direction, from 0 to 1 (default: 0)
  --seed           decides which ones: the same seed loses the same (default: 0)
  --protocol       the protocol version it claims to speak, to see it refused
  --replay         plays a recorded run again without a server, compares what the bot sends, and
                   writes <path>.digest: a hash of what the bot knew, every 30 ticks

with the `spike` feature: sixm-bot --spike-listen <addr> | --spike-probe <addr>

exit code: 0 when the bot stayed for the whole duration, or did what it did in the recording; 1
when it did not; 2 for a wrong command line; 3 when the recording has another file format, 4 when
it speaks another protocol";

/// What to do.
#[derive(Debug, PartialEq)]
pub enum Mode {
    Help,
    Play(Box<Options>),
    /// Replays the recording at this path.
    Replay(PathBuf),
    #[cfg(feature = "spike")]
    SpikeListen(SocketAddr),
    #[cfg(feature = "spike")]
    SpikeProbe(SocketAddr),
}

/// One player.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub server: SocketAddr,
    pub scenario: Scenario,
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

/// Parses the arguments after the program name. Both `--flag value` and `--flag=value` work.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Mode, String> {
    let mut server = None;
    let mut options = Options::default();
    let (mut rtt, mut loss, mut seed) = (Duration::ZERO, 0.0, 0);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy().into_owned();
        let (flag, inline) = match text.split_once('=') {
            Some((flag, value)) => (flag, Some(OsString::from(value))),
            None => (text.as_str(), None),
        };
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
            "--duration" => options.duration = duration(&value()?.to_string_lossy())?,
            "--name" => options.name = value()?.to_string_lossy().into_owned(),
            "--position-log" => options.position_log = Some(PathBuf::from(value()?)),
            "--observer-log" => options.observer_log = Some(PathBuf::from(value()?)),
            "--record" => options.record = Some(PathBuf::from(value()?)),
            "--record-max-mb" => {
                options.record_max_mb = number(flag, &value()?, |&megabytes| megabytes > 0)?;
            }
            "--rtt-ms" => rtt = Duration::from_millis(number(flag, &value()?, |&ms| ms <= 10_000)?),
            "--loss" => loss = number(flag, &value()?, |part| (0.0..=1.0).contains(part))?,
            "--seed" => seed = number(flag, &value()?, |_| true)?,
            "--protocol" => options.protocol = protocol(&value()?.to_string_lossy())?,
            "--replay" => {
                let path = PathBuf::from(value()?);
                return alone(flag, args.next()).map(|()| Mode::Replay(path));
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
    options.link = SimConfig::symmetric(rtt, loss, seed);
    if options.record.is_some() && options.name.len() > MAX_NAME {
        return Err(format!(
            "--record needs a --name of at most {MAX_NAME} bytes"
        ));
    }
    let has_log = options.position_log.is_some() || options.observer_log.is_some();
    if has_log && options.scenario == Scenario::JoinLeave {
        return Err("a position log holds one session, and join_leave has three".to_owned());
    }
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

fn duration(value: &str) -> Result<Duration, String> {
    let (number, unit) = match value.strip_suffix('m') {
        Some(minutes) => (minutes, 60),
        None => (value.strip_suffix('s').unwrap_or(value), 1),
    };
    let seconds = number.parse::<u32>().ok().filter(|&number| number > 0);
    seconds
        .map(|number| Duration::from_secs(u64::from(number) * unit))
        .ok_or_else(|| format!("--duration needs seconds or minutes, such as 60s, got `{value}`"))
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
        let replay = Mode::Replay(PathBuf::from("a.sixmrec"));
        assert_eq!(run(&["--replay", "a.sixmrec"]), Ok(replay));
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
            &[
                "--server=1.1.1.1:1",
                "--scenario=join_leave",
                "--position-log=a",
            ],
            &[
                "--server=1.1.1.1:1",
                "--scenario=join_leave",
                "--observer-log=a",
            ],
            &["--replay"],
            &["--replay", "a", "--server=1.1.1.1:1"],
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
