//! The command line of the server.

use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::PathBuf;

use sixm_net::record::DEFAULT_MAX_MB;

pub const USAGE: &str = "usage: sixm-server [--config <path>] [--record <path>] \
     [--record-max-mb <n>] [--resource <path>] [--resmon <address>] [--issue-license]";

/// Parsed arguments.
#[derive(Debug, PartialEq, Eq)]
pub struct Args {
    /// `--help`: print the usage and stop.
    pub help: bool,
    /// Config file, when not the default one.
    pub config: Option<PathBuf>,
    /// File to record the network traffic into; `None` records nothing.
    pub record: Option<PathBuf>,
    /// Size cap of that file in MB.
    pub record_max_mb: u64,
    /// A package to start that is not in the folder of the server.
    pub resource: Option<PathBuf>,
    /// Where to stream what each resource costs.
    pub resmon: Option<SocketAddr>,
    /// `--issue-license`: change a license key into a license file and stop.
    pub issue_license: bool,
}

/// Parses the arguments after the program name. Both `--flag value` and `--flag=value` work.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Args, String> {
    let mut parsed = Args {
        help: false,
        config: None,
        record: None,
        record_max_mb: DEFAULT_MAX_MB,
        resource: None,
        resmon: None,
        issue_license: false,
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy().into_owned();
        let (flag, inline) = match text.split_once('=') {
            Some((flag, value)) => (flag, Some(OsString::from(value))),
            None => (text.as_str(), None),
        };
        let mut value = || {
            inline
                .clone()
                .or_else(|| args.next())
                .filter(|value| !value.is_empty())
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag {
            "--help" | "-h" => {
                parsed.help = true;
                return Ok(parsed);
            }
            "--issue-license" if inline.is_none() => parsed.issue_license = true,
            "--config" => parsed.config = Some(PathBuf::from(value()?)),
            "--record" => parsed.record = Some(PathBuf::from(value()?)),
            "--record-max-mb" => {
                let value = value()?.to_string_lossy().into_owned();
                parsed.record_max_mb = value
                    .parse()
                    .ok()
                    .filter(|&megabytes| megabytes > 0)
                    .ok_or_else(|| format!("--record-max-mb needs a number, got `{value}`"))?;
            }
            "--resource" => parsed.resource = Some(PathBuf::from(value()?)),
            "--resmon" => {
                let value = value()?.to_string_lossy().into_owned();
                let address: Option<SocketAddr> = value.parse().ok();
                // What a server costs is nobody's business elsewhere, and nothing encrypts it.
                let address = address.filter(|it| it.ip().is_loopback());
                parsed.resmon = Some(address.ok_or_else(|| {
                    format!("--resmon needs an address such as 127.0.0.1:30121, got `{value}`")
                })?);
            }
            _ => return Err(format!("unknown argument: {text}")),
        }
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::{Args, parse};

    fn run(args: &[&str]) -> Result<Args, String> {
        parse(args.iter().map(Into::into))
    }

    #[test]
    fn both_value_forms_are_accepted() {
        let expected = Args {
            help: false,
            config: Some("a.toml".into()),
            record: Some("b.sixmrec".into()),
            record_max_mb: 5,
            resource: Some("phone".into()),
            resmon: Some(([127, 0, 0, 1], 5000).into()),
            issue_license: false,
        };
        let spaced = [
            "--config",
            "a.toml",
            "--record",
            "b.sixmrec",
            "--record-max-mb",
            "5",
            "--resource",
            "phone",
            "--resmon",
            "127.0.0.1:5000",
        ];
        assert_eq!(run(&spaced).as_ref(), Ok(&expected));
        let inline = [
            "--config=a.toml",
            "--record=b.sixmrec",
            "--record-max-mb=5",
            "--resource=phone",
            "--resmon=127.0.0.1:5000",
        ];
        assert_eq!(run(&inline), Ok(expected));
    }

    #[test]
    fn nothing_is_recorded_by_default() {
        let args = run(&[]).expect("no arguments");
        assert_eq!((args.record, args.record_max_mb), (None, 256));
    }

    #[test]
    fn mistakes_are_named() {
        assert_eq!(run(&["--config"]), Err("--config needs a value".into()));
        assert_eq!(run(&["--record="]), Err("--record needs a value".into()));
        assert_eq!(run(&["--bogus"]), Err("unknown argument: --bogus".into()));
        assert!(run(&["--record-max-mb", "0"]).is_err());
        assert!(run(&["--resmon", "0.0.0.0:5000"]).is_err());
        assert!(run(&["--help"]).expect("help").help);
        // A license key does not belong where every program can read it.
        assert!(run(&["--issue-license=abc"]).is_err());
        assert!(run(&["--issue-license"]).expect("a flag").issue_license);
    }
}
