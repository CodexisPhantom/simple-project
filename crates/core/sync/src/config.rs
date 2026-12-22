//! Settings of the sync layer.

use sixm_proto::state::SEAT_COUNT;
use sixm_proto::{MAX_DATAGRAM_PAYLOAD, TARGET_DATAGRAM_PAYLOAD};

/// Room for a header and the longest record there is.
const MIN_DATAGRAM_PAYLOAD: usize = 64;
/// Far below the 65 536 snapshots after which a sequence comes back.
const MAX_BASELINES: usize = 1_024;

/// What the snapshot encoder can be told. The wire layout is not a setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapshotConfig {
    /// Payload a datagram is filled to before the next one starts (networking.md §2.2).
    pub datagram_payload: usize,
    /// Peds near a client that it is told about (networking.md §8). A game build that takes
    /// fewer entities lowers it.
    pub n_ped: usize,
    /// The same for vehicles.
    pub n_vehicle: usize,
    /// Snapshots kept per client to encode later ones against (networking.md §6): 32 at 20 Hz
    /// are 1.6 s. More of them cost memory, fewer cost full snapshots after a loss.
    pub baselines: usize,
}

impl Default for SnapshotConfig {
    /// The initial values of networking.md, to be tuned in M9.
    fn default() -> Self {
        Self {
            datagram_payload: TARGET_DATAGRAM_PAYLOAD,
            n_ped: 64,
            n_vehicle: 16,
            baselines: 32,
        }
    }
}

impl SnapshotConfig {
    /// Records a saturated snapshot carries.
    pub const fn records(&self) -> usize {
        self.n_ped + self.n_vehicle
    }

    /// The payload within what a datagram can be, and long enough for any record.
    pub(crate) fn payload(&self) -> usize {
        self.datagram_payload
            .clamp(MIN_DATAGRAM_PAYLOAD, MAX_DATAGRAM_PAYLOAD)
    }

    /// The ring depth, at least one and short enough for sequences to be unique in it.
    pub(crate) fn ring_depth(&self) -> usize {
        self.baselines.clamp(1, MAX_BASELINES)
    }
}

/// The rules of ownership and seats (networking.md §7).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OwnershipConfig {
    /// Ticks without an update after which an owner loses an entity.
    pub lease_ticks: u32,
    /// Ticks an entity that was taken back stays still.
    pub freeze_ticks: u32,
    /// Farthest a ped may be from a door to enter, in metres.
    pub door_radius_m: f32,
    /// Farthest from the frozen state an update may be and still agree with it, in metres.
    pub return_radius_m: f32,
    /// Updates in a row that must agree before an entity is given back.
    pub agreeing_updates: u8,
    /// Ticks after a disconnect during which a player finds its place again.
    pub rejoin_ticks: u32,
    /// Where each seat, and its door, is from the origin of a vehicle: right, forward and up in
    /// metres. A game fact: it comes from the build data (`[seats]`), and is zero until measured.
    pub seat_offsets: [[f32; 3]; SEAT_COUNT],
}

impl Default for OwnershipConfig {
    /// The initial values of networking.md §7, to be tuned in M4.
    fn default() -> Self {
        Self {
            lease_ticks: 15,
            freeze_ticks: 60,
            door_radius_m: 3.0,
            return_radius_m: 2.0,
            agreeing_updates: 3,
            rejoin_ticks: 30 * 30,
            seat_offsets: [[0.0; 3]; SEAT_COUNT],
        }
    }
}
