//! The command line of the launcher.
//!
//! The system builds it from a `sixm://` link of a web page, so a link is only taken when it is alone:
//! nothing that comes with it can turn into an option.

use std::ffi::OsString;

use sixm_layers::{AddressError, ConnectTarget};

use crate::error::Error;
use crate::update_apply::{self, Swap};

pub const USAGE: &str = "\
Usage: sixm-launcher [sixm://<host>[:<port>]]
       sixm-launcher --version | --help
";

/// What this process is for.
#[derive(Debug, PartialEq, Eq)]
pub enum Start {
    /// Open the window, and ask the user about the server of a link. The link is as it came: the
    /// launcher that acts on it may be another one.
    Window {
        link: Option<String>,
    },
    /// Put another launcher in the place of the one that asks for it.
    Apply(Swap),
    Version,
    Help,
}

pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Start, Error> {
    let args: Vec<_> = args.into_iter().collect();
    if args.first().is_some_and(|it| it == update_apply::FLAG) {
        return Swap::parse(&args[1..]).map(Start::Apply);
    }
    let mut args = args.into_iter().map(OsString::into_string);
    let first = match args.next() {
        None => return Ok(Start::Window { link: None }),
        Some(first) => first.map_err(|_| Error::Arguments)?,
    };
    if args.next().is_some() {
        return Err(Error::Arguments);
    }
    match first.as_str() {
        "--version" => Ok(Start::Version),
        "--help" => Ok(Start::Help),
        // The window explains a bad one: whoever clicked the link sees no console.
        link if !link.starts_with('-') => Ok(Start::Window {
            link: Some(link.to_owned()),
        }),
        _ => Err(Error::Arguments),
    }
}

/// The server of a link, from the command line or from another launcher. Whoever sent it may have
/// looked at it, which does not count here.
pub fn target(link: &str) -> Result<ConnectTarget, AddressError> {
    ConnectTarget::from_link(link)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str]) -> Result<Start, Error> {
        parse(args.iter().map(OsString::from))
    }

    fn link(args: &[&str]) -> Result<ConnectTarget, AddressError> {
        match read(args) {
            Ok(Start::Window { link: Some(link) }) => target(&link),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn uri_argument_is_recognised_before_the_window() {
        for (uri, address) in [
            ("sixm://play.example.net", "play.example.net"),
            ("sixm://play.example.net:30311", "play.example.net:30311"),
            ("sixm://[2001:db8::7]:30311", "[2001:db8::7]:30311"),
        ] {
            let expected = address.parse().expect("an address");
            assert_eq!(link(&[uri]), Ok(expected), "{uri}");
        }
        assert_eq!(link(&["sixm://"]), Err(AddressError::Empty));
        assert_eq!(link(&["http://example.net"]), Err(AddressError::NotALink));
    }

    #[test]
    fn uri_with_query_or_userinfo_is_refused() {
        for uri in [
            "sixm://host?x=1",
            "sixm://me@host",
            "sixm://host/path",
            "sixm://host#x",
        ] {
            assert!(link(&[uri]).is_err(), "{uri}");
        }
    }

    #[test]
    fn nothing_comes_with_a_link() {
        for more in ["--version", "--apply-update", "sixm://other"] {
            assert!(read(&["sixm://host", more]).is_err(), "{more}");
            assert!(read(&[more, "sixm://host"]).is_err(), "{more}");
        }
        assert!(read(&["--apply-update"]).is_err());
    }

    #[test]
    fn the_other_starts() {
        assert_eq!(read(&[]).expect("a start"), Start::Window { link: None });
        assert_eq!(read(&["--version"]).expect("a start"), Start::Version);
        assert_eq!(read(&["--help"]).expect("a start"), Start::Help);
    }

    #[test]
    fn forwarded_url_is_reparsed_on_receipt() {
        let folder = std::env::temp_dir().join(format!("sixm-args-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder");
        let through = |link: &str| {
            sixm_layers::links::forward(&folder, link).expect("sent");
            target(&sixm_layers::links::receive(&folder).expect("a link"))
        };
        let expected = "play.example.net:7".parse().expect("an address");
        assert_eq!(through("sixm://play.example.net:7"), Ok(expected));
        // Whatever the other process is, or says that it has checked.
        for bad in [
            "play.example.net:7",
            "sixm://a?x=1",
            "sixm://u@a",
            "sixm://a --apply-update",
        ] {
            assert!(through(bad).is_err(), "{bad}");
        }
    }
}
