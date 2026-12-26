//! Handshake header, reject codes and control-stream framing.

use crate::error::{Error, Result};
use crate::limits::{
    MAX_BAG_VALUE, MAX_CONTROL_FRAME, MAX_EVENT_PAYLOAD, MAX_NAME_BYTES,
    MAX_REPLICATED_CONVAR_BYTES,
};
use crate::version::{ProtocolVersion, decode_version, encode_version};

pub use crate::generated::control::{
    AdvertisedFile, AdvertisedResource, BagScope, BagValue, CapKind, ControlMessage,
    CreateDenyReason, DenyReason, EntityKind, LeaveReason, OperatorStatement, Owner, Reject,
    ResourceFileHeader, ResourceWant, Seat, TakebackReason, TransferFailReason, TransferFailure,
    WantFile, Welcome,
};
use crate::generated::control::{
    AdvertisedFileWire, AdvertisedResourceWire, ControlMessageWire, RejectWire, ResourceWantWire,
    WantFileWire,
};

mod hello;

pub use hello::{
    HELLO_MAGIC, HELLO_MAX_BYTES, Hello, JOIN_TICKET_BYTES, MAX_DEV_NAME_BYTES, read_hello,
    read_hello_versions,
};

/// Reject code: protocol/bitcode mismatch (`0x10`).
pub const REJECT_PROTOCOL: u16 = RejectCode::Protocol.wire();
/// Reject code: server capacity reached (`0x11`).
pub const REJECT_CAPACITY: u16 = RejectCode::Capacity.wire();
/// Reject code: game build mismatch (`0x12`).
pub const REJECT_BUILD: u16 = RejectCode::Build.wire();
/// Reject code: authentication/ticket rejected (`0x13`).
pub const REJECT_AUTH: u16 = RejectCode::Auth.wire();
/// Reject code: client is banned (`0x14`).
pub const REJECT_BANNED: u16 = RejectCode::Banned.wire();

/// The five handshake reject codes (networking.md §3, §11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RejectCode {
    /// Protocol or bitcode mismatch.
    Protocol,
    /// Server is full.
    Capacity,
    /// Game build differs from the server's build.
    Build,
    /// Join ticket or developer-mode auth was rejected.
    Auth,
    /// Client is banned from this server.
    Banned,
}

impl RejectCode {
    /// All five codes in wire order.
    pub const ALL: [Self; 5] = [
        Self::Protocol,
        Self::Capacity,
        Self::Build,
        Self::Auth,
        Self::Banned,
    ];

    /// The 16-bit wire value.
    pub const fn wire(self) -> u16 {
        match self {
            Self::Protocol => 0x10,
            Self::Capacity => 0x11,
            Self::Build => 0x12,
            Self::Auth => 0x13,
            Self::Banned => 0x14,
        }
    }

    /// Maps a wire value back to a known reject code, if any.
    pub const fn from_wire(raw: u16) -> Option<Self> {
        match raw {
            0x10 => Some(Self::Protocol),
            0x11 => Some(Self::Capacity),
            0x12 => Some(Self::Build),
            0x13 => Some(Self::Auth),
            0x14 => Some(Self::Banned),
            _ => None,
        }
    }

    /// Short label used for diagnostics.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Protocol => "protocol",
            Self::Capacity => "capacity",
            Self::Build => "build",
            Self::Auth => "auth",
            Self::Banned => "banned",
        }
    }
}

impl From<RejectCode> for u16 {
    fn from(code: RejectCode) -> Self {
        code.wire()
    }
}

impl Reject {
    /// Builds a reject with the readable message rendered for the given
    /// server/client versions and limit.
    pub fn new(
        code: RejectCode,
        server: ProtocolVersion,
        server_bitcode: u16,
        limit: u16,
        client: ProtocolVersion,
        client_bitcode: u16,
    ) -> Self {
        let code = code.wire();
        let server_protocol = encode_version(server);
        let client_protocol = encode_version(client);
        let message = Self::render(
            code,
            server_protocol,
            server_bitcode,
            limit,
            client_protocol,
            client_bitcode,
        );
        Self {
            code,
            server_protocol,
            server_bitcode,
            limit,
            message,
        }
    }

    /// Renders the readable rejection text shown by the launcher and logged by
    /// the client. Protocol mismatch uses the template of networking.md §11;
    /// the limit renders as `none` for 0 and as the number otherwise.
    pub fn render(
        code: u16,
        server_protocol: u16,
        server_bitcode: u16,
        limit: u16,
        client_protocol: u16,
        client_bitcode: u16,
    ) -> String {
        let server = decode_version(server_protocol);
        let server_bc = decode_version(server_bitcode);
        let client = decode_version(client_protocol);
        let client_bc = decode_version(client_bitcode);
        let limit_text = if limit == 0 {
            "none".to_owned()
        } else {
            limit.to_string()
        };

        if code == REJECT_PROTOCOL {
            format!(
                "SixM protocol mismatch: server speaks {server} (bitcode {server_bc}), \
                 this client speaks {client} (bitcode {client_bc}).\n\
                 Update the client with the SixM Launcher. Server limit: {limit_text}."
            )
        } else {
            match code {
                REJECT_CAPACITY => {
                    format!("SixM server is full. Server limit: {limit_text}.")
                }
                REJECT_BUILD => format!(
                    "SixM game build mismatch. Update the client with the SixM Launcher. \
                     Server limit: {limit_text}."
                ),
                REJECT_AUTH => format!("SixM authentication rejected. Server limit: {limit_text}."),
                REJECT_BANNED => format!(
                    "SixM access denied: this client is banned from this server. \
                     Server limit: {limit_text}."
                ),
                other => format!(
                    "SixM connection rejected (code 0x{other:02X}). Server limit: {limit_text}."
                ),
            }
        }
    }
}

fn check_name(name: &str) -> Result<()> {
    if name.len() > MAX_NAME_BYTES {
        return Err(Error::NameTooLong {
            len: name.len(),
            max: MAX_NAME_BYTES,
        });
    }
    Ok(())
}

/// Borrowed view of the name fields of an advertised resource, implemented by
/// both the owned type and its wire mirror so the checks cannot drift.
trait AdvertisedNameFields {
    fn name(&self) -> &str;
    fn version(&self) -> &str;
    fn key_id(&self) -> Option<&str>;
    fn capabilities(&self) -> impl Iterator<Item = &str>;
}

impl AdvertisedNameFields for AdvertisedResource {
    fn name(&self) -> &str {
        self.name.as_str()
    }

    fn version(&self) -> &str {
        self.version.as_str()
    }

    fn key_id(&self) -> Option<&str> {
        self.key_id.as_deref()
    }

    fn capabilities(&self) -> impl Iterator<Item = &str> {
        self.capabilities.iter().map(String::as_str)
    }
}

impl AdvertisedNameFields for AdvertisedResourceWire<'_> {
    fn name(&self) -> &str {
        self.name
    }

    fn version(&self) -> &str {
        self.version
    }

    fn key_id(&self) -> Option<&str> {
        self.key_id
    }

    fn capabilities(&self) -> impl Iterator<Item = &str> {
        self.capabilities.iter().copied()
    }
}

/// The name-bearing fields of either [`ControlMessage`] or its wire mirror.
trait ControlNameFields {
    type Advertised<'a>: AdvertisedNameFields
    where
        Self: 'a;

    /// The one name of a message that says who or what came, or which key changed.
    fn only_name(&self) -> Option<&str>;
    fn event_payload(&self) -> Option<&[u8]>;
    fn bag_value(&self) -> Option<&BagValue>;
    fn convar_value(&self) -> Option<&str>;
    fn advertised_resource(&self) -> Option<&Self::Advertised<'_>>;
    fn failed_resource(&self) -> Option<&str>;
}

impl ControlNameFields for ControlMessage {
    type Advertised<'a>
        = AdvertisedResource
    where
        Self: 'a;

    fn only_name(&self) -> Option<&str> {
        match self {
            Self::PlayerJoined { name, .. }
            | Self::ResourceStarted { name, .. }
            | Self::Convar { name, .. }
            | Self::StateBag { key: name, .. } => Some(name),
            _ => None,
        }
    }

    fn bag_value(&self) -> Option<&BagValue> {
        match self {
            Self::StateBag { value, .. } => value.as_ref(),
            _ => None,
        }
    }

    fn convar_value(&self) -> Option<&str> {
        match self {
            Self::Convar { value, .. } => value.as_deref(),
            _ => None,
        }
    }

    fn event_payload(&self) -> Option<&[u8]> {
        match self {
            Self::NetEvent { payload, .. } => Some(payload),
            _ => None,
        }
    }

    fn advertised_resource(&self) -> Option<&Self::Advertised<'_>> {
        match self {
            Self::ResourceAdvertisement(resource) => Some(resource),
            _ => None,
        }
    }

    fn failed_resource(&self) -> Option<&str> {
        match self {
            Self::ResourceTransferFailed(failure) => Some(failure.resource.as_str()),
            _ => None,
        }
    }
}

impl<'wire> ControlNameFields for ControlMessageWire<'wire> {
    type Advertised<'a>
        = AdvertisedResourceWire<'wire>
    where
        Self: 'a;

    fn only_name(&self) -> Option<&str> {
        match self {
            Self::PlayerJoined { name, .. }
            | Self::ResourceStarted { name, .. }
            | Self::Convar { name, .. }
            | Self::StateBag { key: name, .. } => Some(name),
            _ => None,
        }
    }

    fn bag_value(&self) -> Option<&BagValue> {
        match self {
            Self::StateBag { value, .. } => value.as_ref(),
            _ => None,
        }
    }

    fn convar_value(&self) -> Option<&str> {
        match self {
            Self::Convar { value, .. } => value.as_deref(),
            _ => None,
        }
    }

    fn event_payload(&self) -> Option<&[u8]> {
        match self {
            Self::NetEvent { payload, .. } => Some(payload),
            _ => None,
        }
    }

    fn advertised_resource(&self) -> Option<&Self::Advertised<'_>> {
        match self {
            Self::ResourceAdvertisement(resource) => Some(resource),
            _ => None,
        }
    }

    fn failed_resource(&self) -> Option<&str> {
        match self {
            Self::ResourceTransferFailed { resource, .. } => Some(*resource),
            _ => None,
        }
    }
}

impl BagValue {
    /// How much it counts, in bytes: what it holds, without the few bytes that say what it is.
    pub fn size(&self) -> usize {
        match self {
            Self::Boolean(_) => 1,
            Self::Entity(_) | Self::Player(_) => 4,
            Self::Int(_) | Self::Float(_) => 8,
            Self::Position(_) => 12,
            Self::Text(text) => text.len(),
            Self::Texts(texts) => texts.iter().map(|text| text.len() + 1).sum(),
            Self::Ints(numbers) => numbers.len() * 8,
            Self::Entities(entities) => entities.len() * 4,
        }
    }
}

/// Checks the payload of a net event against [`MAX_EVENT_PAYLOAD`], a value of a state bag against
/// [`MAX_BAG_VALUE`], and every name field of either form of a control message against
/// [`MAX_NAME_BYTES`]. File paths are not names: they are bounded by
/// [`MAX_CONTROL_FRAME`], not the 64-byte name cap (networking.md §2.4, §4.2;
/// scripting.md §8).
fn validate_lengths<M: ControlNameFields>(message: &M) -> Result<()> {
    if let Some(name) = message.only_name() {
        check_name(name)?;
    }
    if let Some(payload) = message.event_payload()
        && payload.len() > MAX_EVENT_PAYLOAD
    {
        return Err(Error::EventTooLarge {
            len: payload.len(),
            max: MAX_EVENT_PAYLOAD,
        });
    }
    if let Some(len) = message.bag_value().map(BagValue::size)
        && len > MAX_BAG_VALUE
    {
        let max = MAX_BAG_VALUE;
        return Err(Error::BagValueTooLarge { len, max });
    }
    if let Some(len) = message.convar_value().map(str::len)
        && len > MAX_REPLICATED_CONVAR_BYTES
    {
        let max = MAX_REPLICATED_CONVAR_BYTES;
        return Err(Error::ConvarValueTooLarge { len, max });
    }
    if let Some(resource) = message.advertised_resource() {
        check_name(resource.name())?;
        check_name(resource.version())?;
        if let Some(key_id) = resource.key_id() {
            check_name(key_id)?;
        }
        for capability in resource.capabilities() {
            check_name(capability)?;
        }
    }
    if let Some(resource) = message.failed_resource() {
        check_name(resource)?;
    }
    Ok(())
}

/// One control message as the `bitcode` payload bytes of its frame. The reliable stream owns the
/// length prefix; the 4 KiB control-frame cap and the 64-byte name cap are enforced here.
pub fn encode_control(message: &ControlMessage) -> Result<Vec<u8>> {
    validate_lengths(message)?;
    let encoded = bitcode::encode(message);
    if encoded.len() > MAX_CONTROL_FRAME {
        return Err(Error::ControlFrameTooLarge {
            len: encoded.len(),
            max: MAX_CONTROL_FRAME,
        });
    }
    Ok(encoded)
}

/// [`encode_control`] into the caller's buffer. Returns the number of bytes written.
pub fn frame_control(message: &ControlMessage, out: &mut [u8]) -> Result<usize> {
    let encoded = encode_control(message)?;
    if encoded.len() > out.len() {
        return Err(Error::BufferTooSmall {
            needed: encoded.len(),
            capacity: out.len(),
        });
    }
    out[..encoded.len()].copy_from_slice(&encoded);
    Ok(encoded.len())
}

/// Reads one control frame from its `bitcode` payload bytes.
///
/// The frame is capped at [`MAX_CONTROL_FRAME`] before decode, which bounds
/// the decoder's work and every allocation it can make by a constant factor
/// of the frame length (never an attacker-chosen size). The pinned `bitcode`
/// decoder itself still allocates packed-integer/length scratch and the wire
/// `Vec` containers, and the signature field is decoded as owned bytes.
///
/// Name fields are decoded as borrowed `&str` slices and checked against
/// [`MAX_NAME_BYTES`] before the wire value is converted into the owned
/// [`ControlMessage`], so an oversized name is rejected before it is copied
/// into an owned string or reaches the caller.
pub fn read_control(bytes: &[u8]) -> Result<ControlMessage> {
    if bytes.len() > MAX_CONTROL_FRAME {
        return Err(Error::ControlFrameTooLarge {
            len: bytes.len(),
            max: MAX_CONTROL_FRAME,
        });
    }
    let wire: ControlMessageWire<'_> = bitcode::decode(bytes).map_err(|source| Error::Bitcode {
        reason: source.to_string(),
    })?;
    validate_lengths(&wire)?;
    Ok(wire.into_owned())
}

impl ResourceFileHeader {
    /// The bytes of the first frame of a file stream.
    pub fn frame(&self) -> Result<Vec<u8>> {
        let encoded = bitcode::encode(self);
        check_frame(&encoded)?;
        Ok(encoded)
    }

    /// Reads the first frame of a file stream.
    pub fn read(bytes: &[u8]) -> Result<Self> {
        check_frame(bytes)?;
        bitcode::decode(bytes).map_err(|source| Error::Bitcode {
            reason: source.to_string(),
        })
    }
}

fn check_frame(bytes: &[u8]) -> Result<()> {
    if bytes.len() > MAX_CONTROL_FRAME {
        return Err(Error::ControlFrameTooLarge {
            len: bytes.len(),
            max: MAX_CONTROL_FRAME,
        });
    }
    Ok(())
}

impl ControlMessageWire<'_> {
    fn into_owned(self) -> ControlMessage {
        match self {
            Self::Welcome(welcome) => ControlMessage::Welcome(welcome),
            Self::Reject(reject) => ControlMessage::Reject(reject.into_owned()),
            Self::PlayerJoined { session, name } => ControlMessage::PlayerJoined {
                session,
                name: name.to_owned(),
            },
            Self::PlayerLeft { session, reason } => ControlMessage::PlayerLeft { session, reason },
            Self::EntityExit { entity } => ControlMessage::EntityExit { entity },
            Self::SeatRequest { vehicle, seat } => ControlMessage::SeatRequest { vehicle, seat },
            Self::SeatRelease { vehicle, seat } => ControlMessage::SeatRelease { vehicle, seat },
            Self::SeatGranted {
                vehicle,
                seat,
                vehicle_owner,
            } => ControlMessage::SeatGranted {
                vehicle,
                seat,
                vehicle_owner,
            },
            Self::SeatDenied {
                vehicle,
                seat,
                reason,
            } => ControlMessage::SeatDenied {
                vehicle,
                seat,
                reason,
            },
            Self::OwnershipRevoked { entity, reason } => {
                ControlMessage::OwnershipRevoked { entity, reason }
            }
            Self::TimeSync {
                server_tick,
                client_tick,
            } => ControlMessage::TimeSync {
                server_tick,
                client_tick,
            },
            Self::Convar { name, value } => ControlMessage::Convar {
                name: name.to_owned(),
                value: value.map(str::to_owned),
            },
            Self::EntitySpawned {
                entity,
                kind,
                model,
            } => ControlMessage::EntitySpawned {
                entity,
                kind,
                model,
            },
            Self::EntityCreateRequest {
                kind,
                model,
                position,
                heading,
            } => ControlMessage::EntityCreateRequest {
                kind,
                model,
                position,
                heading,
            },
            Self::EntityCreateDenied { reason } => ControlMessage::EntityCreateDenied { reason },
            Self::SpawnFailed { entity } => ControlMessage::SpawnFailed { entity },
            Self::Environment {
                version,
                minute_of_day,
                weather,
            } => ControlMessage::Environment {
                version,
                minute_of_day,
                weather,
            },
            Self::ResourceAdvertisement(resource) => {
                ControlMessage::ResourceAdvertisement(Box::new(resource.into_owned()))
            }
            Self::ResourceWantList { wants } => ControlMessage::ResourceWantList {
                wants: wants
                    .into_iter()
                    .map(ResourceWantWire::into_owned)
                    .collect(),
            },
            Self::ResourceTransferFailed {
                resource,
                digest,
                file,
                reason,
            } => ControlMessage::ResourceTransferFailed(Box::new(TransferFailure {
                resource: resource.to_owned(),
                digest,
                file: file.map(str::to_owned),
                reason,
            })),
            Self::ResourceStarted { resource, name } => ControlMessage::ResourceStarted {
                resource,
                name: name.to_owned(),
            },
            Self::ResourceStopped { resource } => ControlMessage::ResourceStopped { resource },
            Self::NetEvent {
                resource,
                event,
                payload,
            } => ControlMessage::NetEvent {
                resource,
                event,
                payload,
            },
            Self::StateBag { bag, key, value } => ControlMessage::StateBag {
                bag,
                key: key.to_owned(),
                value,
            },
        }
    }
}

impl RejectWire<'_> {
    fn into_owned(self) -> Reject {
        Reject {
            code: self.code,
            server_protocol: self.server_protocol,
            server_bitcode: self.server_bitcode,
            limit: self.limit,
            message: self.message.to_owned(),
        }
    }
}

impl AdvertisedResourceWire<'_> {
    fn into_owned(self) -> AdvertisedResource {
        AdvertisedResource {
            name: self.name.to_owned(),
            version: self.version.to_owned(),
            package_digest: self.package_digest,
            key_id: self.key_id.map(str::to_owned),
            signature: self.signature,
            capabilities: self.capabilities.into_iter().map(str::to_owned).collect(),
            files: self
                .files
                .into_iter()
                .map(AdvertisedFileWire::into_owned)
                .collect(),
            part: self.part,
            parts: self.parts,
            withheld: self.withheld,
            statement: self.statement,
        }
    }
}

impl AdvertisedFileWire<'_> {
    fn into_owned(self) -> AdvertisedFile {
        AdvertisedFile {
            path: self.path.to_owned(),
            size: self.size,
            sha256: self.sha256,
        }
    }
}

impl WantFileWire<'_> {
    fn into_owned(self) -> WantFile {
        WantFile {
            path: self.path.to_owned(),
            have: self.have,
        }
    }
}

impl ResourceWantWire<'_> {
    fn into_owned(self) -> ResourceWant {
        ResourceWant {
            package_digest: self.package_digest,
            files: self
                .files
                .into_iter()
                .map(WantFileWire::into_owned)
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests;
