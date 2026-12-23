//! What a game server says to the master list and how it signs it (services.md §6), and what the list
//! says to a launcher ([`ListingPage`], [`ServerDetail`]; services.md §7).
//!
//! Every message of a server is `bitcode`, signed by the identity key of the server over
//! `domain || sha256(message)`. The domain names the kind of the message, so that one cannot be
//! passed off as another. Each has a `sequence` that only goes up: a captured message is worth
//! nothing. A server that starts takes the Unix time in milliseconds as its first one, which is
//! above everything it sent before it stopped.

use bitcode::{Decode, DecodeOwned, Encode};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::key::{KeyList, PUBLIC_KEY_LEN};
use crate::signature::{SIGNATURE_LEN, verify_detached};
use crate::token::license::LICENSE_CERTIFICATE_LEN;

/// The HTTP header with the signature, in unpadded base64url.
pub const SIGNATURE_HEADER: &str = "x-sixm-signature";
/// Longest heartbeat in bytes.
pub const MAX_HEARTBEAT_BYTES: usize = 512;
/// Longest registration in bytes.
pub const MAX_REGISTRATION_BYTES: usize = 2048;

/// A message to the master list.
pub trait ListingMessage: Encode + DecodeOwned {
    /// What its signature starts with.
    const DOMAIN: &'static [u8];
}

/// What the browser shows of a server and a heartbeat may change.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct ServerStatus {
    /// Players on the server now, as the server counts them.
    pub players_online: u16,
    /// Places on the server. 0 is no limit.
    pub max_players: u16,
    /// Ticks in a second.
    pub tick_rate: u8,
    /// The protocol a client needs.
    pub protocol_version: u16,
    /// Where players connect: `host:port`, with an IPv6 address in brackets.
    pub address: String,
    /// Free text of the operator.
    pub region: String,
    /// Free texts of the operator.
    pub tags: Vec<String>,
}

/// Puts a server on the list, or changes what the list says of it.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct Registration {
    /// Higher than in every message before.
    pub sequence: u64,
    /// The license certificate for `server_key`.
    pub certificate: [u8; LICENSE_CERTIFICATE_LEN],
    /// The identity key that signs this message.
    pub server_key: [u8; PUBLIC_KEY_LEN],
    /// The name in the browser.
    pub name: String,
    /// What the detail page shows, a JSON object.
    pub info: String,
    /// The rest of the row.
    pub status: ServerStatus,
}

/// Says that a server is still there.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct Heartbeat {
    /// The license of the server.
    pub server_id: u128,
    /// Higher than in every message before.
    pub sequence: u64,
    /// The row as it is now.
    pub status: ServerStatus,
}

/// Takes a server off the list until it registers again.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct Delist {
    /// The license of the server.
    pub server_id: u128,
    /// Higher than in every message before.
    pub sequence: u64,
}

impl ListingMessage for Registration {
    const DOMAIN: &'static [u8] = b"sixm-registration-v1";
}

impl ListingMessage for Heartbeat {
    const DOMAIN: &'static [u8] = b"sixm-heartbeat-v1";
}

impl ListingMessage for Delist {
    const DOMAIN: &'static [u8] = b"sixm-delist-v1";
}

/// The answer to a registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode)]
pub struct Registered {
    /// The id for the messages that follow. It is the id of the license.
    pub server_id: u128,
    /// Seconds until the first heartbeat is due.
    pub next_interval_s: u16,
}

/// The answer to a heartbeat.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct HeartbeatAck {
    /// Whether players see the server. If not, and the license is active, it registers again.
    pub listed: bool,
    /// The state of the license.
    pub license: LicenseState,
    /// Seconds until the next heartbeat is due.
    pub next_interval_s: u16,
    /// The keys the services sign with now.
    pub signing_keys: Option<KeyList>,
}

/// What the services know of a license.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode)]
pub enum LicenseState {
    /// It is good.
    Active,
    /// Its year is over.
    Expired,
    /// It was taken back.
    Revoked,
}

/// Servers on one page of the browser.
pub const LISTINGS_PER_PAGE: usize = 50;

/// One server in the browser. Its public key is its name for the services and its identity on the
/// network; the services tell nobody the license behind it.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct Listing {
    /// The identity key of the server.
    pub server_key: [u8; PUBLIC_KEY_LEN],
    /// The name the operator gave it.
    pub name: String,
    /// Where players connect: `host:port`, with an IPv6 address in brackets.
    pub address: String,
    /// Free text of the operator.
    pub region: String,
    /// Free texts of the operator.
    pub tags: Vec<String>,
    /// Players on the server, as the server counts them.
    pub players_online: u16,
    /// Places on the server. 0 is no limit.
    pub max_players: u16,
    /// The protocol a client needs.
    pub protocol_version: u16,
    /// The time of the last heartbeat, in Unix seconds.
    pub last_seen: u64,
}

/// A page of the browser.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct ListingPage {
    /// At most [`LISTINGS_PER_PAGE`], in the order that was asked for.
    pub servers: Vec<Listing>,
    /// Whether another page follows.
    pub has_more: bool,
}

/// What a server publishes of itself next to its [`Listing`].
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct ServerDetail {
    /// Changes with `info`. Whoever sends it back gets the detail only if it is another one.
    pub digest: [u8; 16],
    /// A JSON object the operator wrote. Nobody checked what it says.
    pub info: String,
}

/// Encodes `message` and lets `sign` sign it with the identity key of the server.
pub fn seal<M: ListingMessage>(
    message: &M,
    sign: impl FnOnce(&[u8]) -> [u8; SIGNATURE_LEN],
) -> (Vec<u8>, [u8; SIGNATURE_LEN]) {
    let body = bitcode::encode(message);
    let signature = sign(&signed_bytes::<M>(&body));
    (body, signature)
}

/// Reads a message without trusting it: [`verify`] comes next, with the key it has to have.
pub fn read<M: ListingMessage>(body: &[u8]) -> Result<M> {
    bitcode::decode(body).map_err(|_| Error::MalformedMessage)
}

/// Checks that `server_key` signed `body` as an `M`.
pub fn verify<M: ListingMessage>(
    body: &[u8],
    signature: &[u8; SIGNATURE_LEN],
    server_key: &[u8; PUBLIC_KEY_LEN],
) -> Result<()> {
    verify_detached(server_key, &signed_bytes::<M>(body), signature)
}

fn signed_bytes<M: ListingMessage>(body: &[u8]) -> Vec<u8> {
    [M::DOMAIN, &Sha256::digest(body)].concat()
}

impl HeartbeatAck {
    /// Writes the answer.
    pub fn encode(&self) -> Vec<u8> {
        bitcode::encode(self)
    }

    /// Reads an answer of the services.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        bitcode::decode(bytes).map_err(|_| Error::MalformedMessage)
    }
}

impl Registered {
    /// Writes the answer.
    pub fn encode(&self) -> Vec<u8> {
        bitcode::encode(self)
    }

    /// Reads an answer of the services.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        bitcode::decode(bytes).map_err(|_| Error::MalformedMessage)
    }
}

impl ListingPage {
    /// Writes the page.
    pub fn encode(&self) -> Vec<u8> {
        bitcode::encode(self)
    }

    /// Reads a page of the services.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        bitcode::decode(bytes).map_err(|_| Error::MalformedMessage)
    }
}

impl ServerDetail {
    /// Writes the detail.
    pub fn encode(&self) -> Vec<u8> {
        bitcode::encode(self)
    }

    /// Reads a detail of the services.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        bitcode::decode(bytes).map_err(|_| Error::MalformedMessage)
    }
}
