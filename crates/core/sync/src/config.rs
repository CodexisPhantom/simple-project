//! Settings of the sync layer.

use sixm_proto::{MAX_DATAGRAM_PAYLOAD, TARGET_DATAGRAM_PAYLOAD};

/// Room for a header and the longest record there is.
const MIN_DATAGRAM_PAYLOAD: usize = 64;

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
}

impl Default for SnapshotConfig {
    /// The initial values of networking.md, to be tuned in M9.
    fn default() -> Self {
        Self {
            datagram_payload: TARGET_DATAGRAM_PAYLOAD,
            n_ped: 64,
            n_vehicle: 16,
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
}
