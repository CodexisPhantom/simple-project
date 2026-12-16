//! Handshake header, reject codes and control-stream framing.

use crate::error::{Error, Result};
use crate::limits::{MAX_CONTROL_FRAME, MAX_NAME_BYTES};
use crate::version::{ProtocolVersion, decode_version, encode_version};

pub use crate::generated::control::{
    AdvertisedFile, AdvertisedResource, CapKind, ControlMessage, CreateDenyReason, DenyReason,
    EntityKind, LeaveReason, Owner, Reject, ResourceFileHeader, ResourceWant, Seat, TakebackReason,
    TransferFailReason, WantFile, Welcome,
};
use crate::generated::control::{
    AdvertisedFileWire, AdvertisedResourceWire, ControlMessageWire, ResourceWantWire, WantFileWire,
};

mod hello;

pub use hello::{
    HELLO_MAGIC, HELLO_MAX_BYTES, Hello, JOIN_TICKET_BYTES, MAX_DEV_NAME_BYTES, read_hello,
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

fn validate_names(message: &ControlMessage) -> Result<()> {
    match message {
        ControlMessage::PlayerJoined { name, .. } => check_name(name),
        ControlMessage::ResourceAdvertisement(resource) => {
            check_name(&resource.name)?;
            check_name(&resource.version)?;
            if let Some(key_id) = &resource.key_id {
                check_name(key_id)?;
            }
            for capability in &resource.capabilities {
                check_name(capability)?;
            }
            for file in &resource.files {
                check_name(&file.path)?;
            }
            Ok(())
        }
        ControlMessage::ResourceWantList { wants } => {
            for want in wants {
                for file in &want.files {
                    check_name(&file.path)?;
                }
            }
            Ok(())
        }
        ControlMessage::ResourceTransferFailed { resource, file, .. } => {
            check_name(resource)?;
            if let Some(path) = file {
                check_name(path)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Frames one control message as length-prefixed-`bitcode` payload bytes into
/// the caller's buffer and returns the number of bytes written.
///
/// The reliable stream owns the length prefix; this function enforces the
/// 4 KiB control-frame cap and the 64-byte name cap before writing.
pub fn frame_control(message: &ControlMessage, out: &mut [u8]) -> Result<usize> {
    validate_names(message)?;
    let encoded = bitcode::encode(message);
    if encoded.len() > MAX_CONTROL_FRAME {
        return Err(Error::ControlFrameTooLarge {
            len: encoded.len(),
            max: MAX_CONTROL_FRAME,
        });
    }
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
/// The frame length is capped at [`MAX_CONTROL_FRAME`] before decode. Names
/// are decoded as borrowed slices and checked against [`MAX_NAME_BYTES`]
/// before any owned `String` or `Vec` is allocated, so an oversized claim is
/// rejected before allocation.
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
    validate_wire_names(&wire)?;
    Ok(wire.into_owned())
}

fn validate_wire_names(wire: &ControlMessageWire<'_>) -> Result<()> {
    match wire {
        ControlMessageWire::PlayerJoined { name, .. } => check_name(name),
        ControlMessageWire::ResourceAdvertisement(resource) => check_wire_resource(resource),
        ControlMessageWire::ResourceWantList { wants } => {
            for want in wants {
                for file in &want.files {
                    check_name(file.path)?;
                }
            }
            Ok(())
        }
        ControlMessageWire::ResourceTransferFailed { resource, file, .. } => {
            check_name(resource)?;
            if let Some(path) = file {
                check_name(path)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn check_wire_resource(resource: &AdvertisedResourceWire<'_>) -> Result<()> {
    check_name(resource.name)?;
    check_name(resource.version)?;
    if let Some(key_id) = resource.key_id {
        check_name(key_id)?;
    }
    for capability in &resource.capabilities {
        check_name(capability)?;
    }
    for file in &resource.files {
        check_name(file.path)?;
    }
    Ok(())
}

impl ControlMessageWire<'_> {
    fn into_owned(self) -> ControlMessage {
        match self {
            Self::Welcome(welcome) => ControlMessage::Welcome(welcome),
            Self::Reject(reject) => ControlMessage::Reject(reject),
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
                ControlMessage::ResourceAdvertisement(resource.into_owned())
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
            } => ControlMessage::ResourceTransferFailed {
                resource: resource.to_owned(),
                digest,
                file: file.map(str::to_owned),
                reason,
            },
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
