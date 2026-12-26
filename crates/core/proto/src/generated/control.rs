//! generated, do not edit
//!
//! `bitcode`-derived control-stream message types. Variant order and field
//! order are the wire contract: changing either is a protocol version bump
//! (networking.md §11, ADR-0016). The pinned encoder version lives in the
//! workspace `Cargo.toml` (`bitcode` pin `=0.6.9`) and in
//! [`crate::PINNED_BITCODE`].

use bitcode::{Decode, Encode};

/// Server's handshake parameters (`Welcome`, bitcode).
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct Welcome {
    /// Assigned session id.
    pub session: u32,
    /// Server tick at admission.
    pub server_tick: u32,
    /// Effective simulation tick rate.
    pub tick_hz: u16,
    /// Effective snapshot rate.
    pub snapshot_hz: u16,
    /// Maximum remote peds in the interest set.
    pub n_ped: u16,
    /// Maximum remote vehicles in the interest set.
    pub n_vehicle: u16,
    /// Interpolation delay the client must apply.
    pub interp_delay_ms: u16,
    /// Effective datagram payload cap.
    pub datagram_cap: u16,
    /// Routing bucket of the admitted player.
    pub routing_bucket: u16,
}

/// Handshake rejection (`Reject`, bitcode).
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct Reject {
    /// Reject code (`0x10`-`0x14`; see [`crate::REJECT_PROTOCOL`] etc.).
    pub code: u16,
    /// Server's protocol version as a wire value.
    pub server_protocol: u16,
    /// Server's `bitcode` major.minor as a wire value.
    pub server_bitcode: u16,
    /// Limit associated with the rejection (0 means none).
    pub limit: u16,
    /// Readable message the launcher shows and the client logs.
    pub message: String,
}

/// Why a player left (`PlayerLeft`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode)]
pub enum LeaveReason {
    /// Voluntary disconnect.
    Quit,
    /// Connection or idle timeout.
    Timeout,
    /// Disconnected for validation violations.
    Validation,
    /// Removed by an operator.
    Kicked,
    /// Server is shutting down.
    Shutdown,
}

/// A vehicle seat (networking.md §7.2, 2-bit index).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode)]
pub enum Seat {
    /// Driver seat.
    Driver,
    /// Front-right passenger seat.
    FrontRight,
    /// Rear-left passenger seat.
    RearLeft,
    /// Rear-right passenger seat.
    RearRight,
}

/// Entity owner on the wire (`Owner`, 4 B packed in snapshots).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode)]
pub enum Owner {
    /// The server owns the entity.
    Server,
    /// A client owns the entity, named by its client id.
    Client(u16),
}

/// Why a seat request was denied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode)]
pub enum DenyReason {
    /// The requesting ped is outside the door radius.
    TooFar,
    /// The seat is taken or the vehicle is mid-transfer.
    Occupied,
    /// The ped and vehicle are in different routing buckets.
    WrongBucket,
    /// A passenger grant would leave the vehicle without a driver.
    NoDriver,
}

/// Why ownership was taken back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode)]
pub enum TakebackReason {
    /// Speed violation.
    Speed,
    /// Teleport violation.
    Teleport,
    /// Illegal state change.
    StateChange,
    /// Owner was silent past the lease.
    Silent,
    /// Ownership handed to another client.
    Handover,
    /// Owner disconnected.
    Disconnect,
}

/// Replicated entity kind (v1: ped or vehicle only, networking.md §7.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode)]
pub enum EntityKind {
    /// A pedestrian.
    Ped,
    /// A vehicle.
    Vehicle,
}

/// Why a client `EntityCreateRequest` was denied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode)]
pub enum CreateDenyReason {
    /// Client creation is disabled (the v1 default).
    Disabled,
    /// A world or bucket entity cap was reached.
    CapReached,
    /// The model is outside the server's allowlist.
    ModelNotAllowed,
    /// The requested position is outside the world or codec bounds.
    OutOfBounds,
    /// The client's create rate bucket was empty.
    RateLimited,
}

/// One advertised file inside a resource advertisement (networking.md §4.2).
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct AdvertisedFile {
    /// Relative path inside the package.
    pub path: String,
    /// File length in bytes.
    pub size: u64,
    /// SHA-256 of the file.
    pub sha256: [u8; 32],
}

/// One paginated resource advertisement (networking.md §4.2 class 1).
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct AdvertisedResource {
    /// Resource name.
    pub name: String,
    /// Resource version.
    pub version: String,
    /// SHA-256 over the canonical package entry list.
    pub package_digest: [u8; 32],
    /// Publisher key id when signed.
    pub key_id: Option<String>,
    /// Publisher signature when signed.
    pub signature: Option<Vec<u8>>,
    /// Effective client capability names.
    pub capabilities: Vec<String>,
    /// Client-side files and the manifest only; `server_scripts` never appear.
    pub files: Vec<AdvertisedFile>,
    /// One-based page number.
    pub part: u32,
    /// Total page count.
    pub parts: u32,
    /// For each file the client does not get, the hash of its entry in the package entry list.
    pub withheld: Vec<[u8; 32]>,
    /// The operator's word for the publisher, when signed.
    pub statement: Option<OperatorStatement>,
}

/// What the operator of a server says about a signed package: this publisher's key is accepted for
/// it (security.md §10).
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct OperatorStatement {
    /// The server's identity key, whose fingerprint the client pinned.
    pub server_key: [u8; 32],
    /// The key of the publisher.
    pub publisher_key: [u8; 32],
    /// Ed25519 of the server key over the resource name, version, package digest and publisher key.
    pub signature: Vec<u8>,
}

/// One wanted file inside a want list (networking.md §4.2 class 2).
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct WantFile {
    /// Relative path inside the package.
    pub path: String,
    /// Bytes already staged under a matching header; 0 for a fresh file.
    pub have: u64,
}

/// One package's missing/changed files (networking.md §4.2 class 2).
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct ResourceWant {
    /// Package digest the wishes apply to.
    pub package_digest: [u8; 32],
    /// Files wanted from that package.
    pub files: Vec<WantFile>,
}

/// Which resource-transfer cap an advertisement violated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode)]
pub enum CapKind {
    /// Per-file byte cap.
    File,
    /// Files-per-package cap.
    PackageFiles,
    /// Bytes-per-package cap.
    PackageBytes,
    /// Total bytes advertised per server.
    ServerTotal,
}

/// What failed of a package (networking.md §4.2 class 4).
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct TransferFailure {
    /// Resource name.
    pub resource: String,
    /// Package digest.
    pub digest: [u8; 32],
    /// File path when the failure is file-specific.
    pub file: Option<String>,
    /// Failure reason.
    pub reason: TransferFailReason,
}

/// Why a resource transfer failed (networking.md §4.2 class 4).
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub enum TransferFailReason {
    /// Completed-file SHA-256 mismatch.
    HashMismatch {
        /// Expected digest from the advertisement.
        expected: [u8; 32],
        /// Digest of the received bytes.
        actual: [u8; 32],
    },
    /// Signature verification failed.
    SignatureFailed,
    /// The advertisement exceeded a client cap.
    OverCap(CapKind),
    /// The stream ended before the file was complete.
    Truncated,
    /// The advertisement or the manifest breaks a rule.
    Invalid,
    /// The client could not store the package.
    NotStored,
}

/// Header frame for one resource file stream (networking.md §4.2 class 3).
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct ResourceFileHeader {
    /// Package digest the stream belongs to.
    pub package_digest: [u8; 32],
    /// Relative path inside the package.
    pub path: String,
    /// File length in bytes.
    pub size: u64,
    /// SHA-256 of the complete file.
    pub sha256: [u8; 32],
    /// Byte offset the stream starts from.
    pub offset: u64,
}

/// Reliable-stream control messages (networking.md §2.1, §7.8, §4.1, §7.6).
///
/// `Hello` is deliberately absent: it is a fixed-layout handshake header and
/// never enters the `bitcode` codec (networking.md §3, §11). The direction
/// allowlist of §7.8 is enforced by the receiver, not by this codec.
#[derive(Debug, Clone, PartialEq, Encode, Decode)]
pub enum ControlMessage {
    /// Handshake welcome.
    Welcome(Welcome),
    /// Handshake rejection.
    Reject(Reject),
    /// A player joined the server.
    PlayerJoined {
        /// Session id of the joining player.
        session: u32,
        /// Display name (at most `MAX_NAME_BYTES` on the wire).
        name: String,
    },
    /// A player left the server.
    PlayerLeft {
        /// Session id of the leaving player.
        session: u32,
        /// Why the player left.
        reason: LeaveReason,
    },
    /// An entity left this client's interest set.
    EntityExit {
        /// Entity id.
        entity: u32,
    },
    /// A client asks to occupy a seat.
    SeatRequest {
        /// Vehicle entity id.
        vehicle: u32,
        /// Requested seat.
        seat: Seat,
    },
    /// A client releases a seat.
    SeatRelease {
        /// Vehicle entity id.
        vehicle: u32,
        /// Released seat.
        seat: Seat,
    },
    /// A seat request was granted.
    SeatGranted {
        /// Vehicle entity id.
        vehicle: u32,
        /// Granted seat.
        seat: Seat,
        /// Owner of the vehicle after the exchange.
        vehicle_owner: Owner,
    },
    /// A seat request was denied.
    SeatDenied {
        /// Vehicle entity id.
        vehicle: u32,
        /// Requested seat.
        seat: Seat,
        /// Why the request was denied.
        reason: DenyReason,
    },
    /// Ownership of an entity was taken back.
    OwnershipRevoked {
        /// Entity id.
        entity: u32,
        /// Why ownership was taken back.
        reason: TakebackReason,
    },
    /// 1 Hz interpolation clock sync.
    TimeSync {
        /// Server tick.
        server_tick: u32,
        /// Client tick being acknowledged.
        client_tick: u32,
    },
    /// An entity entered this client's interest set (networking.md §7.6).
    EntitySpawned {
        /// Entity id.
        entity: u32,
        /// Ped or vehicle.
        kind: EntityKind,
        /// Build-data model id.
        model: u64,
    },
    /// A client asks the server to create an entity (default deny in v1).
    EntityCreateRequest {
        /// Ped or vehicle.
        kind: EntityKind,
        /// Build-data model id.
        model: u64,
        /// Requested absolute position.
        position: [f32; 3],
        /// Requested heading in radians.
        heading: f32,
    },
    /// A creation request was denied.
    EntityCreateDenied {
        /// Why the request was denied.
        reason: CreateDenyReason,
    },
    /// A client could not spawn an entity it was told about.
    SpawnFailed {
        /// Entity id the client failed to spawn.
        entity: u32,
    },
    /// World clock and weather state (networking.md §4.1).
    Environment {
        /// Server-monotonic version; apply only when strictly newer.
        version: u32,
        /// In-game minute of day (0..=1439).
        minute_of_day: u16,
        /// Opaque index into build-data weather table.
        weather: u16,
    },
    /// One page of a resource advertisement (networking.md §4.2 class 1).
    ResourceAdvertisement(Box<AdvertisedResource>),
    /// Files the client is missing for advertised packages (§4.2 class 2).
    ResourceWantList {
        /// One entry per wanted package.
        wants: Vec<ResourceWant>,
    },
    /// A package transfer failed on the client (§4.2 class 4). Boxed: it is rare, and its two
    /// hashes would more than double the size of every message.
    ResourceTransferFailed(Box<TransferFailure>),
    /// A resource with net events runs on the server from now on (scripting.md §10.1).
    ResourceStarted {
        /// Its id, for the net events of this session.
        resource: u32,
        /// Resource name.
        name: String,
    },
    /// It does not run any more.
    ResourceStopped {
        /// The id it had.
        resource: u32,
    },
    /// An event of a script for the scripts on the other side. Both send it.
    NetEvent {
        /// The id of the resource on the server.
        resource: u32,
        /// Index of the event in the manifest of the resource.
        event: u32,
        /// At most `MAX_EVENT_PAYLOAD` bytes (security.md §5.1).
        payload: Vec<u8>,
    },
    /// One key of a state bag has this value now (scripting.md §10.4). A client sends it only for
    /// an entity it simulates.
    StateBag {
        /// Whose bag it is.
        bag: BagScope,
        /// The key.
        key: String,
        /// Its value, or nothing any more. At most `MAX_BAG_VALUE` bytes.
        value: Option<BagValue>,
    },
    /// A replicated convar has this value now (scripting.md §10.6). Only the server sends it.
    Convar {
        /// At most `MAX_NAME_BYTES` on the wire.
        name: String,
        /// Nothing when clients do not get it any more. At most `MAX_REPLICATED_CONVAR_BYTES`.
        value: Option<String>,
    },
}

/// Whose state a bag holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Encode, Decode)]
pub enum BagScope {
    /// The one of the server.
    Global,
    /// A player, by session id.
    Player(u32),
    /// A generational entity id.
    Entity(u32),
}

/// One value in a state bag.
#[derive(Debug, Clone, PartialEq, Encode, Decode)]
pub enum BagValue {
    /// True or false.
    Boolean(bool),
    /// A whole number.
    Int(i64),
    /// Any other number.
    Float(f64),
    /// A string.
    Text(String),
    /// A place in the world.
    Position([f32; 3]),
    /// A generational entity id.
    Entity(u32),
    /// A player, by session id.
    Player(u32),
    /// A list of strings.
    Texts(Vec<String>),
    /// A list of whole numbers.
    Ints(Vec<i64>),
    /// A list of generational entity ids.
    Entities(Vec<u32>),
}

/// Borrowed-string mirror of [`ControlMessage`] used by the decoder to
/// validate name lengths before converting into the owned message. `bitcode`
/// still allocates the `Vec` containers and the signature bytes while
/// decoding this wire value; the frame cap bounds those allocations.
#[derive(Decode)]
pub(crate) enum ControlMessageWire<'a> {
    Welcome(Welcome),
    Reject(RejectWire<'a>),
    PlayerJoined {
        session: u32,
        name: &'a str,
    },
    PlayerLeft {
        session: u32,
        reason: LeaveReason,
    },
    EntityExit {
        entity: u32,
    },
    SeatRequest {
        vehicle: u32,
        seat: Seat,
    },
    SeatRelease {
        vehicle: u32,
        seat: Seat,
    },
    SeatGranted {
        vehicle: u32,
        seat: Seat,
        vehicle_owner: Owner,
    },
    SeatDenied {
        vehicle: u32,
        seat: Seat,
        reason: DenyReason,
    },
    OwnershipRevoked {
        entity: u32,
        reason: TakebackReason,
    },
    TimeSync {
        server_tick: u32,
        client_tick: u32,
    },
    EntitySpawned {
        entity: u32,
        kind: EntityKind,
        model: u64,
    },
    EntityCreateRequest {
        kind: EntityKind,
        model: u64,
        position: [f32; 3],
        heading: f32,
    },
    EntityCreateDenied {
        reason: CreateDenyReason,
    },
    SpawnFailed {
        entity: u32,
    },
    Environment {
        version: u32,
        minute_of_day: u16,
        weather: u16,
    },
    ResourceAdvertisement(AdvertisedResourceWire<'a>),
    ResourceWantList {
        wants: Vec<ResourceWantWire<'a>>,
    },
    ResourceTransferFailed {
        resource: &'a str,
        digest: [u8; 32],
        file: Option<&'a str>,
        reason: TransferFailReason,
    },
    ResourceStarted {
        resource: u32,
        name: &'a str,
    },
    ResourceStopped {
        resource: u32,
    },
    NetEvent {
        resource: u32,
        event: u32,
        payload: Vec<u8>,
    },
    StateBag {
        bag: BagScope,
        key: &'a str,
        value: Option<BagValue>,
    },
    Convar {
        name: &'a str,
        value: Option<&'a str>,
    },
}

#[derive(Decode)]
pub(crate) struct RejectWire<'a> {
    pub code: u16,
    pub server_protocol: u16,
    pub server_bitcode: u16,
    pub limit: u16,
    pub message: &'a str,
}

#[derive(Decode)]
pub(crate) struct AdvertisedFileWire<'a> {
    pub path: &'a str,
    pub size: u64,
    pub sha256: [u8; 32],
}

#[derive(Decode)]
pub(crate) struct AdvertisedResourceWire<'a> {
    pub name: &'a str,
    pub version: &'a str,
    pub package_digest: [u8; 32],
    pub key_id: Option<&'a str>,
    pub signature: Option<Vec<u8>>,
    pub capabilities: Vec<&'a str>,
    pub files: Vec<AdvertisedFileWire<'a>>,
    pub part: u32,
    pub parts: u32,
    pub withheld: Vec<[u8; 32]>,
    pub statement: Option<OperatorStatement>,
}

#[derive(Decode)]
pub(crate) struct WantFileWire<'a> {
    pub path: &'a str,
    pub have: u64,
}

#[derive(Decode)]
pub(crate) struct ResourceWantWire<'a> {
    pub package_digest: [u8; 32],
    pub files: Vec<WantFileWire<'a>>,
}
