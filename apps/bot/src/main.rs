//! SixM bot: a headless client driven by a fake game.
//!
//! # Owns
//! A client process with no game, used by the MVP exit test, the load tests and the headless
//! resource tests (D1, D18).
//!
//! # Must not
//! Contain game-specific code beyond the fake game.
//! Hold logic worth a test; that lives in the core crates.
//!
//! # Depends on
//! `sixm-telemetry`; `sixm-net` behind the opt-in `spike` feature for the M1 spike 6 probe and
//! echo listener (planned: `sixm-client-core`, `sixm-game-api`, `sixm-sync`, `sixm-proto`,
//! `sixm-common`).
//!
//! # Entry points
//! `main`.

use std::ffi::OsString;
use std::process::ExitCode;

#[cfg(feature = "spike")]
use std::net::SocketAddr;

use sixm_telemetry::Role;

#[cfg(feature = "spike")]
const USAGE: &str = "usage: sixm-bot [--spike-listen <addr> | --spike-probe <addr>]";
#[cfg(not(feature = "spike"))]
const USAGE: &str = "usage: sixm-bot";

#[derive(Debug, PartialEq, Eq)]
enum Mode {
    Idle,
    Help,
    #[cfg(feature = "spike")]
    SpikeListen(SocketAddr),
    #[cfg(feature = "spike")]
    SpikeProbe(SocketAddr),
}

#[cfg(feature = "spike")]
fn parse_args<I>(args: I) -> Result<Mode, String>
where
    I: IntoIterator<Item = OsString>,
{
    let mut args = args.into_iter();
    let mut mode = None;
    while let Some(arg) = args.next() {
        let flag = arg.to_string_lossy();
        match flag.as_ref() {
            "--help" | "-h" => return Ok(Mode::Help),
            "--spike-listen" | "--spike-probe" => {
                if mode.is_some() {
                    return Err("only one of --spike-listen or --spike-probe may be given".into());
                }
                let Some(value) = args.next() else {
                    return Err(format!("{flag} needs a socket address"));
                };
                let value = value.to_string_lossy();
                let addr: SocketAddr = value
                    .parse()
                    .map_err(|error| format!("invalid socket address `{value}`: {error}"))?;
                mode = Some(if flag == "--spike-listen" {
                    Mode::SpikeListen(addr)
                } else {
                    Mode::SpikeProbe(addr)
                });
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(mode.unwrap_or(Mode::Idle))
}

#[cfg(not(feature = "spike"))]
fn parse_args<I>(args: I) -> Result<Mode, String>
where
    I: IntoIterator<Item = OsString>,
{
    let Some(arg) = args.into_iter().next() else {
        return Ok(Mode::Idle);
    };
    let flag = arg.to_string_lossy();
    match flag.as_ref() {
        "--help" | "-h" => Ok(Mode::Help),
        other => Err(format!("unknown argument: {other}")),
    }
}

#[cfg(feature = "spike")]
fn run_spike_probe(target: SocketAddr) -> ExitCode {
    println!(
        "spike6 probe starting target={target} duration_s={} hz={}",
        sixm_net::probe::PROBE_DURATION.as_secs(),
        sixm_net::probe::PROBE_RATE_HZ
    );
    let report = sixm_net::probe::run_probe_blocking(target, sixm_net::probe::PROBE_DURATION);
    println!("{}", report.summary());
    if report.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn main() -> ExitCode {
    sixm_telemetry::crash::panic_hook::install(Role::Bot);
    let mode = match parse_args(std::env::args_os().skip(1)) {
        Ok(mode) => mode,
        Err(error) => {
            eprintln!("error: {error}");
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match mode {
        Mode::Idle => ExitCode::SUCCESS,
        Mode::Help => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        #[cfg(feature = "spike")]
        Mode::SpikeListen(addr) => match sixm_net::probe::run_echo_server_blocking(addr) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("error: spike6 listen on {addr} failed: {error}");
                ExitCode::from(1)
            }
        },
        #[cfg(feature = "spike")]
        Mode::SpikeProbe(target) => run_spike_probe(target),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn help_prints_usage() {
        assert_eq!(parse_args(args(&["--help"])), Ok(Mode::Help));
        assert_eq!(parse_args(args(&["-h"])), Ok(Mode::Help));
    }

    #[test]
    fn no_arguments_is_idle() {
        assert_eq!(parse_args(args(&[])), Ok(Mode::Idle));
    }

    #[test]
    fn unknown_argument_is_rejected() {
        assert!(parse_args(args(&["--bogus"])).is_err());
    }

    #[cfg(feature = "spike")]
    #[test]
    fn valid_spike_flags_parse_socket_addresses() {
        let address: SocketAddr = "127.0.0.1:30210".parse().expect("address");
        assert_eq!(
            parse_args(args(&["--spike-listen", "127.0.0.1:30210"])),
            Ok(Mode::SpikeListen(address))
        );
        assert_eq!(
            parse_args(args(&["--spike-probe", "127.0.0.1:30210"])),
            Ok(Mode::SpikeProbe(address))
        );
    }

    #[cfg(feature = "spike")]
    #[test]
    fn conflicting_and_incomplete_spike_flags_are_rejected() {
        assert!(
            parse_args(args(&[
                "--spike-listen",
                "127.0.0.1:1",
                "--spike-probe",
                "127.0.0.1:2",
            ]))
            .is_err()
        );
        assert!(parse_args(args(&["--spike-listen"])).is_err());
        assert!(parse_args(args(&["--spike-probe", "not-an-address"])).is_err());
    }

    #[cfg(not(feature = "spike"))]
    #[test]
    fn spike_flags_are_rejected_without_the_spike_feature() {
        assert!(parse_args(args(&["--spike-listen", "127.0.0.1:30210"])).is_err());
        assert!(parse_args(args(&["--spike-probe", "127.0.0.1:30210"])).is_err());
    }
}
