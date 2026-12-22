//! The command line of the bot.

use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use crate::scenario::Scenario;

pub const USAGE: &str = "\
usage: sixm-bot --server <addr> [--scenario idle|walk] [--duration <n>s|<n>m]
                [--name <name>] [--position-log <path>]

  --server        address of the server, such as 127.0.0.1:30210
  --scenario      what the player does (default: idle)
  --duration      how long it stays (default: 60s)
  --name          its name on a developer-mode server (default: bot-<process id>)
  --position-log  file for where its ped was on each tick

with the `spike` feature: sixm-bot --spike-listen <addr> | --spike-probe <addr>

exit code: 0 when the bot stayed for the whole duration, 1 when it did not, 2 for a wrong
command line";

/// What to do.
#[derive(Debug, PartialEq)]
pub enum Mode {
    Help,
    Play(Options),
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
}

/// Parses the arguments after the program name. Both `--flag value` and `--flag=value` work.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Mode, String> {
    let mut server = None;
    let mut options = Options {
        server: SocketAddr::from(([127, 0, 0, 1], 0)),
        scenario: Scenario::Idle,
        duration: Duration::from_secs(60),
        name: format!("bot-{}", std::process::id()),
        position_log: None,
    };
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
            #[cfg(feature = "spike")]
            "--spike-listen" | "--spike-probe" => {
                let at = address(flag, &value()?)?;
                let mode = match flag {
                    "--spike-listen" => Mode::SpikeListen(at),
                    _ => Mode::SpikeProbe(at),
                };
                return match args.next() {
                    None => Ok(mode),
                    Some(_) => Err(format!("{flag} goes alone")),
                };
            }
            _ => return Err(format!("unknown argument: {text}")),
        }
    }
    options.server = server.ok_or("--server is missing")?;
    Ok(Mode::Play(options))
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
        ];
        let expected = Options {
            server: "127.0.0.1:30210".parse().expect("address"),
            scenario: Scenario::Walk,
            duration: Duration::from_secs(120),
            name: "ann".to_owned(),
            position_log: Some(PathBuf::from("a.plog")),
        };
        assert_eq!(run(&both), Ok(Mode::Play(expected)));

        let Ok(Mode::Play(options)) = run(&["--server", "[::1]:1", "--duration", "5"]) else {
            panic!("the rest has defaults");
        };
        assert_eq!(options.scenario, Scenario::Idle);
        assert_eq!(options.duration, Duration::from_secs(5));
        assert!(options.name.starts_with("bot-"));
    }

    #[test]
    fn a_wrong_command_line_is_refused() {
        assert_eq!(
            run(&["--bogus", "-h"]),
            Err("unknown argument: --bogus".to_owned())
        );
        assert_eq!(run(&["-h"]), Ok(Mode::Help));
        for wrong in [
            &[][..],
            &["--server"],
            &["--server", "localhost"],
            &["--server=1.1.1.1:1", "--scenario=fly"],
            &["--server=1.1.1.1:1", "--duration=0s"],
            &["--server=1.1.1.1:1", "--duration=long"],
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
