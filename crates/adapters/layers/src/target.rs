//! The server a launch connects to, and the strict parsers that produce it.
//!
//! An address reaches the launcher from its own text field or from a `sixm://`
//! link, and a web page controls the whole of a link. Both go through one host
//! parser, which refuses what it does not know instead of repairing it
//! (launcher.md §9.3).

use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use sixm_proto::DEFAULT_PORT;
use thiserror::Error;

/// Longest DNS name, and so the longest host.
const MAX_HOST: usize = 253;
/// Longest label of a DNS name.
const MAX_LABEL: usize = 63;
/// `[`, `]`, `:` and five digits around the longest host.
const MAX_ADDRESS: usize = MAX_HOST + 8;
const SCHEME: &str = "sixm://";

/// A server address: a host name or an IP address, and a port.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ConnectTarget {
    host: Host,
    port: u16,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Host {
    /// Lowercase ASCII.
    Name(String),
    V4(Ipv4Addr),
    V6(Ipv6Addr),
}

/// Why an address is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum AddressError {
    /// Nothing before the port.
    #[error("the address names no server")]
    Empty,
    /// More characters than any address has.
    #[error("the address is too long")]
    TooLong,
    /// Neither a host name nor an IP address. An international name must be
    /// given in its ASCII form, so that a look-alike letter cannot pass.
    #[error("the address holds no valid host name or IP address")]
    InvalidHost,
    /// Not a number from 1 to 65535.
    #[error("the port must be a number from 1 to 65535")]
    InvalidPort,
    /// A link of another scheme.
    #[error("not a sixm:// link")]
    NotALink,
}

impl ConnectTarget {
    /// Parses a `sixm://host[:port]` link. Anything after the port, a user name,
    /// a query, a fragment and an escape are all refused.
    pub fn from_link(link: &str) -> Result<Self, AddressError> {
        let (scheme, address) = link
            .split_at_checked(SCHEME.len())
            .ok_or(AddressError::NotALink)?;
        if !scheme.eq_ignore_ascii_case(SCHEME) {
            return Err(AddressError::NotALink);
        }
        address.parse()
    }

    /// The host, without the brackets of an IPv6 address.
    pub fn host(&self) -> String {
        match &self.host {
            Host::Name(name) => name.clone(),
            Host::V4(ip) => ip.to_string(),
            Host::V6(ip) => ip.to_string(),
        }
    }

    /// The port.
    pub fn port(&self) -> u16 {
        self.port
    }
}

/// Parses `host`, `host:port`, `ip:port` and `[v6]:port`.
impl FromStr for ConnectTarget {
    type Err = AddressError;

    fn from_str(address: &str) -> Result<Self, AddressError> {
        if address.len() > MAX_ADDRESS {
            return Err(AddressError::TooLong);
        }
        let (host, port) = match address.strip_prefix('[') {
            Some(rest) => {
                let (ip, rest) = rest.split_once(']').ok_or(AddressError::InvalidHost)?;
                let ip = ip.parse().map_err(|_| AddressError::InvalidHost)?;
                let port = match rest.strip_prefix(':') {
                    Some(port) => Some(port),
                    None if rest.is_empty() => None,
                    None => return Err(AddressError::InvalidPort),
                };
                (Host::V6(ip), port)
            }
            None => match address.split_once(':') {
                Some((host, port)) => (parse_host(host)?, Some(port)),
                None => (parse_host(address)?, None),
            },
        };
        let port = port.map_or(Ok(DEFAULT_PORT), parse_port)?;
        Ok(Self { host, port })
    }
}

fn parse_port(port: &str) -> Result<u16, AddressError> {
    // `u16::from_str` would accept a leading `+`.
    let digits = port.bytes().all(|byte| byte.is_ascii_digit());
    match port.parse() {
        Ok(port @ 1..) if digits => Ok(port),
        _ => Err(AddressError::InvalidPort),
    }
}

fn parse_host(host: &str) -> Result<Host, AddressError> {
    if host.is_empty() {
        return Err(AddressError::Empty);
    }
    if let Ok(ip) = host.parse() {
        return Ok(Host::V4(ip));
    }
    let valid = |label: &str| {
        (1..=MAX_LABEL).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    };
    // Resolvers read a name that ends in a number as an odd spelling of an IPv4
    // address: `1` is 0.0.0.1, and so is `0x1`.
    let numeric = |label: &str| {
        let hexadecimal = label.get(..2).is_some_and(|x| x.eq_ignore_ascii_case("0x"));
        hexadecimal || label.bytes().all(|byte| byte.is_ascii_digit())
    };
    let is_name = host.len() <= MAX_HOST
        && host.split('.').all(valid)
        && !host.rsplit('.').next().is_some_and(numeric);
    if is_name {
        Ok(Host::Name(host.to_ascii_lowercase()))
    } else {
        Err(AddressError::InvalidHost)
    }
}

impl fmt::Display for ConnectTarget {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.host {
            Host::Name(name) => write!(formatter, "{name}:{}", self.port),
            Host::V4(ip) => write!(formatter, "{ip}:{}", self.port),
            Host::V6(ip) => write!(formatter, "[{ip}]:{}", self.port),
        }
    }
}

/// How the user chose the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConnectOrigin {
    /// A `sixm://` link. The user must confirm the address before anything
    /// starts: the link is another party's text.
    Uri,
    /// The address field.
    Field,
    /// A row of the server browser.
    Browser,
    /// The server of the last session.
    Last,
}
