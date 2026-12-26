//! The launch file: how the launcher tells the client which server to join
//! (launcher.md §9.2).
//!
//! The layer sits between the two processes and shares no socket with either, so
//! the target travels in `launch\pending.json`. The launcher writes it before it
//! starts the layer; the client consumes it once, by renaming it. The nonce comes
//! back in the status file, which proves that the two belong together.

use std::fmt;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use semver::Version;
use serde::{Deserialize, Serialize};
use sixm_security::JOIN_TICKET_LEN;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::channel::Channel;
use crate::error::{Error, Result};
use crate::target::{ConnectOrigin, ConnectTarget};

/// Version of the file's schema.
pub const LAUNCH_SCHEMA: u32 = 1;
/// The file a launcher writes.
pub const PENDING_FILE: &str = "pending.json";
/// The name it takes once consumed. Kept until the next launch, for a report.
pub const USED_FILE: &str = "pending.used.json";
/// How old a launch file may be when it is consumed (initial, launcher.md §9.2).
/// It keeps a forgotten file from choosing the server of a manual start.
pub const FRESHNESS: Duration = Duration::from_secs(120);

const TEMPORARY_FILE: &str = "pending.json.tmp";
/// More than any launch file needs.
const MAX_FILE_BYTES: u64 = 16 * 1024;

/// How old a ticket may be when the client goes to the server with it. It is good for 60 seconds
/// (security.md §7.2), and the way takes some of them.
pub const TICKET_FRESHNESS: Duration = Duration::from_secs(50);
/// What [`ClientError::code`](crate::status::ClientError::code) says while the client waits for
/// another ticket.
pub const TICKET_EXPIRED: &str = "ticket_expired";

/// A join ticket on its way from the services to the server. Nothing here reads it.
#[derive(Clone, PartialEq, Eq)]
pub struct Ticket(pub [u8; JOIN_TICKET_LEN]);

/// Whoever reads a ticket in a log could join with it.
impl fmt::Debug for Ticket {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Ticket")
    }
}

/// One launch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchRequest {
    /// Identifies the launch; the client repeats it in the status file.
    pub nonce: Uuid,
    /// When the launcher wrote the file. Whole seconds are kept.
    pub created_at: SystemTime,
    /// The server to join.
    pub target: ConnectTarget,
    /// The update channel of the installed client.
    pub channel: Channel,
    /// Version of the launcher.
    pub launcher: Version,
    /// Process id of the launcher.
    pub launcher_pid: u32,
    /// Where the address came from.
    pub origin: ConnectOrigin,
    /// For a server that looks at accounts. It is as old as [`created_at`](Self::created_at).
    pub ticket: Option<Ticket>,
}

impl LaunchRequest {
    /// A launch by this process, now, with a new nonce and no ticket.
    pub fn new(
        target: ConnectTarget,
        origin: ConnectOrigin,
        channel: Channel,
        launcher: Version,
        now: SystemTime,
    ) -> Self {
        Self {
            nonce: Uuid::new_v4(),
            created_at: now,
            target,
            channel,
            launcher,
            launcher_pid: std::process::id(),
            origin,
            ticket: None,
        }
    }
}

/// What a log line may say about a launch.
impl fmt::Display for LaunchRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "nonce={} target={}", self.nonce, self.target)
    }
}

/// The JSON of launcher.md §3. Unknown keys are ignored: the launcher may be
/// newer than the client.
#[derive(Serialize, Deserialize)]
struct Document {
    schema: u32,
    nonce: Uuid,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    launcher: Launcher,
    channel: Channel,
    origin: ConnectOrigin,
    target: Target,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ticket: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Launcher {
    version: Version,
    pid: u32,
}

#[derive(Serialize, Deserialize)]
struct Target {
    address: String,
}

/// Writes the launch file into `dir`, replacing the one of an earlier launch, and
/// returns its path: the value of `SIXM_LAUNCH`.
///
/// The folder and the file belong to the user alone. On Windows they inherit that
/// from the user's application data folder, on Unix it is set here.
pub fn write_pending(request: &LaunchRequest, dir: &Path) -> Result<PathBuf> {
    let bytes = encode(request)?;
    create_private_dir(dir)?;
    let (temporary, pending) = (dir.join(TEMPORARY_FILE), dir.join(PENDING_FILE));
    let mut file = create_private_file(&temporary)?;
    file.write_all(&bytes)?;
    // On disk before the rename, or a power cut could leave an empty launch file.
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, &pending)?;
    tracing::info!("launch file written: {request}");
    Ok(pending)
}

fn encode(request: &LaunchRequest) -> Result<Vec<u8>> {
    let created_at = OffsetDateTime::from(request.created_at);
    let document = Document {
        schema: LAUNCH_SCHEMA,
        nonce: request.nonce,
        created_at: created_at.truncate_to_second(),
        launcher: Launcher {
            version: request.launcher.clone(),
            pid: request.launcher_pid,
        },
        channel: request.channel,
        origin: request.origin,
        target: Target {
            address: request.target.to_string(),
        },
        ticket: (request.ticket.as_ref()).map(|it| URL_SAFE_NO_PAD.encode(it.0)),
    };
    serde_json::to_vec_pretty(&document).map_err(Error::LaunchFile)
}

/// Takes the launch file of `dir`, at most once. `None` when there is none, or
/// when another process took it first.
///
/// A file that is refused stays where it is, for a report; the next launch
/// replaces it.
pub fn consume(dir: &Path, now: SystemTime) -> Result<Option<LaunchRequest>> {
    let pending = dir.join(PENDING_FILE);
    let mut bytes = Vec::new();
    match File::open(&pending) {
        Ok(file) => file.take(MAX_FILE_BYTES).read_to_end(&mut bytes)?,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let request = decode(&bytes)?;
    // A clock that was set back meanwhile must not make a file last forever.
    let age = match now.duration_since(request.created_at) {
        Ok(age) => age,
        Err(ahead) => ahead.duration(),
    };
    if age > FRESHNESS {
        return Err(Error::StaleLaunch {
            age,
            nonce: request.nonce,
        });
    }
    match fs::rename(&pending, dir.join(USED_FILE)) {
        Ok(()) => Ok(Some(request)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// The `schema` of a document. Read before the rest, which may have another shape
/// in another version.
pub(crate) fn schema_of(bytes: &[u8]) -> serde_json::Result<u32> {
    #[derive(Deserialize)]
    struct Schema {
        schema: u32,
    }
    serde_json::from_slice(bytes).map(|Schema { schema }| schema)
}

fn decode(bytes: &[u8]) -> Result<LaunchRequest> {
    let schema = schema_of(bytes).map_err(Error::LaunchFile)?;
    if schema != LAUNCH_SCHEMA {
        return Err(Error::SchemaVersion {
            file: PENDING_FILE,
            found: schema,
            expected: LAUNCH_SCHEMA,
        });
    }
    let document: Document = serde_json::from_slice(bytes).map_err(Error::LaunchFile)?;
    let ticket = document.ticket.map(|it| {
        let bytes = URL_SAFE_NO_PAD.decode(it).ok();
        let ticket = bytes.and_then(|it| it.try_into().ok()).map(Ticket);
        // Without the text, which may be most of a ticket.
        let error = || <serde_json::Error as serde::de::Error>::custom("not a ticket");
        ticket.ok_or_else(|| Error::LaunchFile(error()))
    });
    Ok(LaunchRequest {
        nonce: document.nonce,
        created_at: document.created_at.into(),
        target: document.target.address.parse()?,
        channel: document.channel,
        launcher: document.launcher.version,
        launcher_pid: document.launcher.pid,
        origin: document.origin,
        ticket: ticket.transpose()?,
    })
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    // The mode above does not apply to a folder that was already there.
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    Ok(())
}

fn create_private_file(path: &Path) -> Result<File> {
    // A leftover of an interrupted write may have other permissions.
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    Ok(options.open(path)?)
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use sixm_proto::DEFAULT_PORT;

    use super::*;
    use crate::target::AddressError;

    /// The keys of launcher.md §9.2, and no credential among them.
    #[test]
    fn payload_has_no_credentials() {
        let request = LaunchRequest::new(
            "play.example.net:30120".parse().expect("address"),
            ConnectOrigin::Uri,
            Channel::Stable,
            Version::new(0, 1, 0),
            UNIX_EPOCH + Duration::from_millis(1_771_060_022_345),
        );
        let bytes = encode(&request).expect("JSON");
        let json: serde_json::Value = serde_json::from_slice(&bytes).expect("JSON");
        let keys = |value: &serde_json::Value| -> Vec<String> {
            value.as_object().expect("object").keys().cloned().collect()
        };
        assert_eq!(
            keys(&json),
            [
                "channel",
                "created_at",
                "launcher",
                "nonce",
                "origin",
                "schema",
                "target"
            ]
        );
        assert_eq!(keys(&json["launcher"]), ["pid", "version"]);
        assert_eq!(keys(&json["target"]), ["address"]);
        assert_eq!(json["created_at"], "2026-02-14T09:07:02Z");
        assert_eq!(json["origin"], "uri");
        assert_eq!(json["channel"], "stable");
        assert_eq!(json["target"]["address"], "play.example.net:30120");

        // What the log says of it.
        assert_eq!(
            request.to_string(),
            format!("nonce={} target=play.example.net:30120", request.nonce)
        );
    }

    #[test]
    fn address_shapes() {
        for (address, host, port, shown) in [
            ("play.example.net", "play.example.net", DEFAULT_PORT, None),
            ("Play.Example.NET:1", "play.example.net", 1, None),
            ("localhost:65535", "localhost", 65_535, None),
            ("7days", "7days", DEFAULT_PORT, None),
            ("10.0.0.1:30120", "10.0.0.1", 30_120, None),
            ("[2001:DB8::1]:5", "2001:db8::1", 5, Some("[2001:db8::1]:5")),
            ("[::1]", "::1", DEFAULT_PORT, Some("[::1]:30210")),
        ] {
            let target: ConnectTarget = address.parse().expect(address);
            assert_eq!((target.host().as_str(), target.port()), (host, port));
            let shown = shown.map_or_else(|| format!("{host}:{port}"), str::to_owned);
            assert_eq!(target.to_string(), shown);
            assert_eq!(shown.parse(), Ok(target.clone()), "it reads back");
            let link = format!("sixm://{address}");
            assert_eq!(ConnectTarget::from_link(&link), Ok(target));
        }
    }

    #[test]
    fn malformed_addresses_are_refused() {
        let label = "a".repeat(64);
        let long = "a.".repeat(200);
        for (address, error) in [
            ("", AddressError::Empty),
            (":30120", AddressError::Empty),
            (long.as_str(), AddressError::TooLong),
            (label.as_str(), AddressError::InvalidHost),
            ("a b", AddressError::InvalidHost),
            ("a..b", AddressError::InvalidHost),
            ("-a", AddressError::InvalidHost),
            ("a\n", AddressError::InvalidHost),
            ("exаmple.net", AddressError::InvalidHost), // a Cyrillic letter
            // Resolvers would read these as IPv4 addresses.
            ("1", AddressError::InvalidHost),
            ("10.0.0.256", AddressError::InvalidHost),
            ("0x7f000001", AddressError::InvalidHost),
            ("[::1", AddressError::InvalidHost),
            ("[10.0.0.1]:1", AddressError::InvalidHost),
            ("[fe80::1%eth0]:1", AddressError::InvalidHost),
            ("[::1]1", AddressError::InvalidPort),
            ("::1", AddressError::Empty),
            ("2001:db8::1", AddressError::InvalidHost),
            ("a:", AddressError::InvalidPort),
            ("a:0", AddressError::InvalidPort),
            ("a:+1", AddressError::InvalidPort),
            ("a:65536", AddressError::InvalidPort),
        ] {
            assert_eq!(address.parse::<ConnectTarget>(), Err(error), "{address:?}");
        }
    }

    /// A web page writes the link: it may name a server and nothing else.
    #[test]
    fn a_link_carries_an_address_and_nothing_else() {
        assert!(ConnectTarget::from_link("SIXM://host").is_ok());
        for link in ["", "sixm:", "sixm:/host", "http://host", "host", "é://host"] {
            assert_eq!(ConnectTarget::from_link(link), Err(AddressError::NotALink));
        }
        for link in [
            "sixm://",
            "sixm://user@host",
            "sixm://user:pass@host:1",
            "sixm://host/",
            "sixm://host:1/path",
            "sixm://host?channel=beta",
            "sixm://host#x",
            "sixm://ho%73t",
            "sixm://host --apply-update",
            "sixm://host\" --apply-update",
            "sixm://sixm://host",
            "sixm://host:1:2",
        ] {
            assert!(ConnectTarget::from_link(link).is_err(), "{link}");
        }
    }
}
