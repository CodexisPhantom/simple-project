//! Settings of the sync layer.

use sixm_common::Tick;
use sixm_proto::state::SEAT_COUNT;
use sixm_proto::{MAX_DATAGRAM_PAYLOAD, TARGET_DATAGRAM_PAYLOAD};
use sixm_world::MovementState;

/// Room for a header and the longest record there is.
pub(crate) const MIN_DATAGRAM_PAYLOAD: usize = 64;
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

/// How the entities a client is told about are selected (networking.md §8). How many they are is
/// in [`SnapshotConfig`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InterestConfig {
    /// How much farther than a newcomer a member may be and still keep its place.
    pub hysteresis: f32,
    /// Ticks from one selection to the next.
    pub every_ticks: u32,
    /// How long an entity is left out that the client could not make appear.
    pub exclude_ticks: u32,
    /// An entity no farther than this is in every snapshot, in metres.
    pub full_rate_m: f32,
    /// One farther than this is not, nor one that is not among the `full_rate_count` nearest.
    pub far_m: f32,
    /// How many of the nearest are in every snapshot, if they are within `far_m`.
    pub full_rate_count: usize,
    /// Those others are in every `far_every`th snapshot. 1 sends everybody in every one.
    pub far_every: u16,
}

impl Default for InterestConfig {
    /// The initial values of networking.md §8, to be tuned in M9.
    fn default() -> Self {
        Self {
            hysteresis: 1.2,
            every_ticks: 6,
            exclude_ticks: 300,
            full_rate_m: 15.0,
            far_m: 30.0,
            full_rate_count: 16,
            far_every: 2,
        }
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

/// Which entities may be created besides the peds of players (networking.md §7.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CreateConfig {
    /// Vehicles in one routing bucket.
    pub vehicles_per_bucket: usize,
    /// Peds in one routing bucket, without those of players.
    pub peds_per_bucket: usize,
    /// Whether clients may ask for entities at all.
    pub allow_client_create: bool,
    /// Entities alive that one client asked for.
    pub alive_per_client: usize,
    /// Ticks from one creation a client asked for to the next.
    pub client_interval_ticks: u32,
}

impl Default for CreateConfig {
    /// The initial values of networking.md §7.6, to be tuned in M4 and M9.
    fn default() -> Self {
        Self {
            vehicles_per_bucket: 256,
            peds_per_bucket: 128,
            allow_client_create: false,
            alive_per_client: 4,
            client_interval_ticks: 30,
        }
    }
}

/// The time of day and the weather a server starts with (networking.md §4.1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EnvironmentConfig {
    /// Minutes since midnight, below 1 440.
    pub minute_of_day: u16,
    /// Index into the `[weather]` table of the build data.
    pub weather: u16,
    /// Minutes of the game per real second.
    pub clock_rate: f32,
    /// Ticks after which clients are told again what did not change.
    pub heartbeat_ticks: u32,
}

impl Default for EnvironmentConfig {
    /// The initial values of networking.md §4.1, to be tuned in M4.
    fn default() -> Self {
        Self {
            minute_of_day: 600,
            weather: 0,
            clock_rate: 1.0,
            heartbeat_ticks: 30 * 30,
        }
    }
}

/// Everything the server decides for its players.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayersConfig {
    /// Snapshots per second, 30 at most.
    pub snapshot_hz: u16,
    /// What a snapshot holds.
    pub snapshot: SnapshotConfig,
    /// Bytes per second that a client is sent in datagrams. Above it, a snapshot leaves out the
    /// entities that matter least.
    pub budget_bytes_per_s: u32,
    /// Who sees what.
    pub interest: InterestConfig,
    /// Who simulates what.
    pub ownership: OwnershipConfig,
    /// What an update may claim.
    pub limits: Limits,
    /// Where a new player appears.
    pub spawn_position: [f32; 3],
    /// Model id of the ped of a player.
    pub ped_model: u64,
}

impl Default for PlayersConfig {
    /// 20 snapshots per second (networking.md §4), the budget of §10.3, and the defaults of the
    /// rest.
    fn default() -> Self {
        Self {
            snapshot_hz: 20,
            snapshot: SnapshotConfig::default(),
            budget_bytes_per_s: 20_480,
            interest: InterestConfig::default(),
            ownership: OwnershipConfig::default(),
            limits: Limits::default(),
            spawn_position: [0.0; 3],
            ped_model: 0,
        }
    }
}

/// Ticks per second of the simulation (networking.md §4).
pub(crate) const TICK_HZ: f32 = 30.0;

/// Broken rules within [`Limits::violation_window_ticks`] that cost the owner the entity.
pub const VIOLATIONS_TO_TAKE_BACK: usize = 3;

/// Rejected updates within [`Limits::rejection_window_ticks`] that cost a client its session. No
/// honest client gets there, however bad its connection is.
pub const REJECTIONS_TO_DISCONNECT: usize = 20;

/// What an update may claim (networking.md §7.3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// Fastest a ped moves in each movement state, in m/s, by wire value.
    pub ped_speeds: [f32; 12],
    /// Fastest a vehicle moves, in m/s.
    pub vehicle_speed: f32,
    /// Slack on a speed for quantization and jitter: a factor, then m/s.
    pub speed_factor: f32,
    /// See [`speed_factor`](Self::speed_factor).
    pub speed_slack: f32,
    /// Metres beyond its speed after which a move is a teleport.
    pub teleport_allowance_m: f32,
    /// Ticks behind the server after which an update no longer matters.
    pub stale_ticks: u32,
    /// Ticks ahead of the server that a client's clock may be.
    pub future_ticks: u32,
    /// How far a ped may be from its seat in the first update after it left it, in metres. It gets
    /// out beside the vehicle, and may have gone on before the server knew.
    pub step_out_m: f32,
    /// Ticks after a ped came back to life during which it may appear elsewhere, once.
    pub respawn_ticks: u32,
    /// Ticks in which violations add up to a take-back.
    pub violation_window_ticks: u32,
    /// Ticks in which rejections add up to a disconnect.
    pub rejection_window_ticks: u32,
}

/// From networking.md §7.3, to be measured in M2.
const WALK: f32 = 3.0;
/// From networking.md §7.3, to be measured in M2.
const SPRINT: f32 = 8.0;
/// Assumed, not in the plan: the game moves the ped, so nothing on foot bounds it.
const THROWN: f32 = 60.0;

impl Default for Limits {
    /// The initial values of networking.md §7.3. One that is too low takes entities from honest
    /// players, so where the plan has no value the higher one is used.
    fn default() -> Self {
        Self {
            ped_speeds: MovementState::ALL.map(|movement| match movement {
                MovementState::Idle
                | MovementState::Walk
                | MovementState::Climb
                | MovementState::Swim => WALK,
                MovementState::Run
                | MovementState::Sprint
                | MovementState::Jump
                | MovementState::Land
                | MovementState::EnterVehicle
                | MovementState::InVehicle => SPRINT,
                MovementState::Fall | MovementState::Dead => THROWN,
            }),
            vehicle_speed: 60.0,
            speed_factor: 1.25,
            speed_slack: 0.5,
            teleport_allowance_m: 2.0,
            step_out_m: 3.0,
            stale_ticks: 15,
            future_ticks: 30,
            respawn_ticks: 2 * 30,
            violation_window_ticks: 30,
            rejection_window_ticks: 60 * 30,
        }
    }
}

impl Limits {
    pub(crate) fn ped_speed(&self, movement: MovementState) -> f32 {
        self.ped_speeds[movement as usize]
    }

    /// Whether an update of `tick` that arrives at `now` no longer matters.
    pub(crate) fn is_stale(&self, tick: Tick, now: Tick) -> bool {
        tick.wrapping_add(self.stale_ticks) < now
    }
}
