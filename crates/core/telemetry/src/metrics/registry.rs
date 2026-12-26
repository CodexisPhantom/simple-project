//! Registration and snapshot iteration for the metrics registry.
//!
//! Every metric name in observability.md §5.2 and §5.3 has a constant in
//! [`names`] and a row in [`METRIC_TABLE`]. Registration is dynamic (each
//! writer registers its own handles at startup), but the snapshot iterates in
//! the fixed table order, with any table-unknown name after it in name order,
//! so the output does not depend on registration order.

use std::sync::atomic::{AtomicI64, AtomicU64};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::{BUCKET_SLOTS, Counter, Gauge, Histogram, HistogramInner, Sample};
use crate::error::{Error, Result};

/// The kind of a registered metric.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetricKind {
    /// A monotonic unsigned counter.
    Counter,
    /// A signed gauge.
    Gauge,
    /// A fixed-bucket histogram.
    Histogram,
}

/// The canonical name constants of observability.md §5.2 and §5.3.
///
/// A name is an API: renaming one breaks dashboards and the D1 analysis, so
/// the console and the writers use these constants instead of literals.
pub mod names {
    /// Client frame cost in µs (`sixm-host`, per-frame bounds).
    pub const CLIENT_FRAME_COST_US: &str = "sixm_client_frame_cost_us";
    /// Client tick body cost in µs.
    pub const CLIENT_TICK_COST_US: &str = "sixm_client_tick_cost_us";
    /// Carrier fast-path cost in ns.
    pub const CLIENT_CARRIER_COST_NS: &str = "sixm_client_carrier_cost_ns";
    /// Present detour cost in µs.
    pub const CLIENT_PRESENT_COST_US: &str = "sixm_client_present_cost_us";
    /// Logging cost in ns.
    pub const CLIENT_LOG_COST_NS: &str = "sixm_client_log_cost_ns";
    /// Log lines dropped by the bounded ring.
    pub const CLIENT_LOG_LINES_DROPPED_TOTAL: &str = "sixm_client_log_lines_dropped_total";
    /// Failed log writes.
    pub const CLIENT_LOG_WRITE_ERRORS_TOTAL: &str = "sixm_client_log_write_errors_total";
    /// Process private bytes in MiB.
    pub const CLIENT_RAM_PRIVATE_MB: &str = "sixm_client_ram_private_mb";
    /// Received bytes per second.
    pub const CLIENT_NET_RX_BYTES_PER_S: &str = "sixm_client_net_rx_bytes_per_s";
    /// Sent bytes per second.
    pub const CLIENT_NET_TX_BYTES_PER_S: &str = "sixm_client_net_tx_bytes_per_s";
    /// Snapshot payload size in bytes.
    pub const CLIENT_SNAPSHOT_BYTES: &str = "sixm_client_snapshot_bytes";
    /// Remote entities in the interest set.
    pub const CLIENT_ENTITIES_REMOTE: &str = "sixm_client_entities_remote";
    /// Entities drawn.
    pub const CLIENT_ENTITIES_DRAWN: &str = "sixm_client_entities_drawn";
    /// Spawn pins currently in flight.
    pub const CLIENT_SPAWN_PINS_IN_FLIGHT: &str = "sixm_client_spawn_pins_in_flight";
    /// Spawn pins leaked over the session.
    pub const CLIENT_SPAWN_PINS_LEAKED_TOTAL: &str = "sixm_client_spawn_pins_leaked_total";
    /// Spawn latency in ms.
    pub const CLIENT_SPAWN_LATENCY_MS: &str = "sixm_client_spawn_latency_ms";
    /// Script CPU time in µs.
    pub const CLIENT_SCRIPT_CPU_US: &str = "sixm_client_script_cpu_us";
    /// Time of the calls that show the remote entities of one frame, in µs.
    pub const CLIENT_WRITE_BATCH_US: &str = "sixm_client_write_batch_us";
    /// Calls of the game that showed remote entities.
    pub const CLIENT_WRITE_CALLS_TOTAL: &str = "sixm_client_write_calls_total";
    /// Position-log write errors.
    pub const CLIENT_POSITION_LOG_ERRORS_TOTAL: &str = "sixm_client_position_log_errors_total";
    /// Recorder dropped records.
    pub const CLIENT_RECORD_DROPPED_TOTAL: &str = "sixm_client_record_dropped_total";
    /// Recorder ring size in records.
    pub const CLIENT_RECORD_RING_RECORDS: &str = "sixm_client_record_ring_records";
    /// Recorder file size cap in bytes.
    pub const CLIENT_RECORD_CAP_BYTES: &str = "sixm_client_record_cap_bytes";
    /// Overlay pass cost in µs.
    pub const CLIENT_OVERLAY_COST_US: &str = "sixm_client_overlay_cost_us";
    /// Pictures the browser painted.
    pub const CLIENT_UI_PAINTS_TOTAL: &str = "sixm_client_ui_paints_total";
    /// Pictures the browser painted on the CPU, which are not drawn.
    pub const CLIENT_UI_PAINTS_DROPPED_TOTAL: &str = "sixm_client_ui_paints_dropped_total";
    /// Command lists that drew pages over the game.
    pub const CLIENT_UI_COMPOSITES_TOTAL: &str = "sixm_client_ui_composites_total";
    /// Pictures of pages opened on the game's device.
    pub const CLIENT_UI_TEXTURE_OPENS_TOTAL: &str = "sixm_client_ui_texture_opens_total";
    /// Pictures of pages closed to make room for others.
    pub const CLIENT_UI_TEXTURE_EVICTIONS_TOTAL: &str = "sixm_client_ui_texture_evictions_total";
    /// Working sets of all processes of the browser together in MiB: what they share counts once
    /// for each.
    pub const CLIENT_UI_RAM_WORKING_SET_MB: &str = "sixm_client_ui_ram_working_set_mb";
    /// Private bytes of all processes of the browser together in MiB.
    pub const CLIENT_UI_RAM_PRIVATE_MB: &str = "sixm_client_ui_ram_private_mb";

    /// Server tick duration in µs (per-tick bounds).
    pub const SERVER_TICK_US: &str = "sixm_server_tick_us";
    /// Reading and checking what the clients sent.
    pub const SERVER_STEP_RECEIVE_US: &str = "sixm_server_step_receive_us";
    /// Letting players in and out.
    pub const SERVER_STEP_SESSIONS_US: &str = "sixm_server_step_sessions_us";
    /// The scripts of all resources, and what they ask of the world.
    pub const SERVER_STEP_SCRIPTS_US: &str = "sixm_server_step_scripts_us";
    /// Who simulates what.
    pub const SERVER_STEP_OWNERSHIP_US: &str = "sixm_server_step_ownership_us";
    /// What each client is told about.
    pub const SERVER_STEP_INTEREST_US: &str = "sixm_server_step_interest_us";
    /// Queueing the messages of the control streams.
    pub const SERVER_STEP_MESSAGES_US: &str = "sixm_server_step_messages_us";
    /// Writing the echoes and snapshots.
    pub const SERVER_STEP_SNAPSHOTS_US: &str = "sixm_server_step_snapshots_us";
    /// Time of day, weather and the metrics themselves.
    pub const SERVER_STEP_REST_US: &str = "sixm_server_step_rest_us";
    /// Server ticks over the B5 budget.
    pub const SERVER_TICK_OVERRUNS_TOTAL: &str = "sixm_server_tick_overruns_total";
    /// Observed server tick rate in Hz.
    pub const SERVER_TICK_RATE_HZ: &str = "sixm_server_tick_rate_hz";
    /// Connected server players.
    pub const SERVER_PLAYERS: &str = "sixm_server_players";
    /// Entities in the server world.
    pub const SERVER_ENTITIES: &str = "sixm_server_entities";
    /// Server received bytes per second.
    pub const SERVER_NET_RX_BYTES_PER_S: &str = "sixm_server_net_rx_bytes_per_s";
    /// Server sent bytes per second.
    pub const SERVER_NET_TX_BYTES_PER_S: &str = "sixm_server_net_tx_bytes_per_s";
    /// Server net queue depth in messages.
    pub const SERVER_NET_QUEUE_DEPTH: &str = "sixm_server_net_queue_depth";
    /// Server resident set size in MiB.
    pub const SERVER_RAM_RSS_MB: &str = "sixm_server_ram_rss_mb";
    /// Server script CPU time per tick in µs.
    pub const SERVER_SCRIPT_CPU_US_PER_TICK: &str = "sixm_server_script_cpu_us_per_tick";
    /// Server recorder dropped records.
    pub const SERVER_RECORD_DROPPED_TOTAL: &str = "sixm_server_record_dropped_total";
    /// Server recorder ring size in records.
    pub const SERVER_RECORD_RING_RECORDS: &str = "sixm_server_record_ring_records";
    /// Server recorder file size cap in bytes.
    pub const SERVER_RECORD_CAP_BYTES: &str = "sixm_server_record_cap_bytes";
    /// Server validation rejects.
    pub const SERVER_VALIDATION_REJECTS_TOTAL: &str = "sixm_server_validation_rejects_total";
    /// Servers that left the master list because they were silent.
    pub const SERVICES_LISTINGS_EXPIRED_TOTAL: &str = "sixm_services_listings_expired_total";
    /// Heartbeats with a rise in players that is hard to believe.
    pub const SERVICES_IMPLAUSIBLE_COUNTS_TOTAL: &str = "sixm_services_implausible_counts_total";
    /// Password hashes the services are working on.
    pub const SERVICES_PASSWORD_HASHES: &str = "sixm_services_password_hashes";
    /// Time of a heartbeat of a server, from the first byte of the request to the answer.
    pub const SERVICES_HEARTBEAT_US: &str = "sixm_services_heartbeat_us";
    /// Heartbeats that were answered with a 5xx.
    pub const SERVICES_HEARTBEAT_ERRORS_TOTAL: &str = "sixm_services_heartbeat_errors_total";
    /// Time of a page of the server browser.
    pub const SERVICES_BROWSE_US: &str = "sixm_services_browse_us";
    /// Answers with a 5xx, of every route but the health check.
    pub const SERVICES_ERRORS_TOTAL: &str = "sixm_services_errors_total";
    /// Requests that were refused because every password hash was busy.
    pub const SERVICES_PASSWORD_BUSY_TOTAL: &str = "sixm_services_password_busy_total";
    /// Mails that wait to be sent.
    pub const SERVICES_MAIL_QUEUED: &str = "sixm_services_mail_queued";
    /// Age of the oldest of them.
    pub const SERVICES_MAIL_OLDEST_S: &str = "sixm_services_mail_oldest_s";
    /// 1 while the database answers, else 0.
    pub const SERVICES_DB_UP: &str = "sixm_services_db_up";
    /// Connections to the database that are in use.
    pub const SERVICES_DB_CONNECTIONS_USED: &str = "sixm_services_db_connections_used";
    /// Passes over silent servers or old data that failed.
    pub const SERVICES_PASS_ERRORS_TOTAL: &str = "sixm_services_pass_errors_total";
    /// Sessions that ended because a used refresh token came back.
    pub const SERVICES_SESSIONS_REUSED_TOTAL: &str = "sixm_services_sessions_reused_total";
    /// Diagnostics reports that were kept.
    pub const SERVICES_REPORTS_TAKEN_TOTAL: &str = "sixm_services_reports_taken_total";
    /// Diagnostics reports that were refused.
    pub const SERVICES_REPORTS_REFUSED_TOTAL: &str = "sixm_services_reports_refused_total";
    /// Servers that reports hide until an administrator decides.
    pub const SERVICES_SERVERS_FLAGGED: &str = "sixm_services_servers_flagged";
    /// Join tickets that were refused, for each reason in the answer.
    pub const SERVICES_TICKETS_REFUSED_TOTAL: [&str; 3] = [
        "sixm_services_tickets_refused_total{reason=\"invalid_token\"}",
        "sixm_services_tickets_refused_total{reason=\"email_not_verified\"}",
        "sixm_services_tickets_refused_total{reason=\"server_full\"}",
    ];
    /// Net events of clients that were refused.
    pub const SERVER_EVENT_REJECTS_TOTAL: &str = "sixm_server_event_rejects_total";
    /// Commands of players that may not run them.
    pub const SERVER_COMMANDS_DENIED_TOTAL: &str = "sixm_server_commands_denied_total";
    /// State that clients wrote and the server did not take.
    pub const SERVER_STATE_REJECTS_TOTAL: &str = "sixm_server_state_rejects_total";
    /// Players moved to another routing bucket.
    pub const SERVER_BUCKET_MOVES_TOTAL: &str = "sixm_server_bucket_moves_total";
    /// Entity creations denied by policy (labelled by `reason`).
    pub const SERVER_ENTITY_CREATE_DENIED_TOTAL: &str = "sixm_server_entity_create_denied_total";
    /// Entities spawned by the server.
    pub const SERVER_ENTITIES_SPAWNED_TOTAL: &str = "sixm_server_entities_spawned_total";
    /// Bytes of datagrams each client was sent in a second, a value per client and second.
    pub const SERVER_CLIENT_TX_BYTES_PER_S: &str = "sixm_server_client_tx_bytes_per_s";
    /// Bytes that the client that got most was sent in datagrams in the last second.
    pub const SERVER_CLIENT_BUDGET_BYTES_PER_S: &str = "sixm_server_client_budget_bytes_per_s";
    /// Records left out of snapshots because their client was at its budget.
    pub const SERVER_SNAPSHOT_RECORDS_DROPPED_TOTAL: &str =
        "sixm_server_snapshot_records_dropped_total";
    /// Snapshots not sent for the same reason.
    pub const SERVER_SNAPSHOTS_SKIPPED_TOTAL: &str = "sixm_server_snapshots_skipped_total";
    /// Datagrams dropped on the server.
    pub const SERVER_DATAGRAMS_DROPPED_TOTAL: &str = "sixm_server_datagrams_dropped_total";
}

/// One row of the fixed metric name table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MetricSpec {
    /// The canonical metric name.
    pub name: &'static str,
    /// The metric kind.
    pub kind: MetricKind,
    /// The unit shown in the console table.
    pub unit: &'static str,
    /// The bounds set for the metric when the plan fixes one.
    pub bounds: Option<&'static [u64]>,
}

const fn spec(
    name: &'static str,
    kind: MetricKind,
    unit: &'static str,
    bounds: Option<&'static [u64]>,
) -> MetricSpec {
    MetricSpec {
        name,
        kind,
        unit,
        bounds,
    }
}

/// The fixed name table of observability.md §5.2 and §5.3, in plan order.
pub const METRIC_TABLE: &[MetricSpec] = &[
    spec(
        names::CLIENT_FRAME_COST_US,
        MetricKind::Histogram,
        "us",
        Some(super::PER_FRAME_BOUNDS_US),
    ),
    spec(
        names::CLIENT_TICK_COST_US,
        MetricKind::Histogram,
        "us",
        Some(super::PER_FRAME_BOUNDS_US),
    ),
    spec(
        names::CLIENT_CARRIER_COST_NS,
        MetricKind::Histogram,
        "ns",
        None,
    ),
    spec(
        names::CLIENT_PRESENT_COST_US,
        MetricKind::Histogram,
        "us",
        None,
    ),
    spec(names::CLIENT_LOG_COST_NS, MetricKind::Histogram, "ns", None),
    spec(
        names::CLIENT_LOG_LINES_DROPPED_TOTAL,
        MetricKind::Counter,
        "lines",
        None,
    ),
    spec(
        names::CLIENT_LOG_WRITE_ERRORS_TOTAL,
        MetricKind::Counter,
        "writes",
        None,
    ),
    spec(names::CLIENT_RAM_PRIVATE_MB, MetricKind::Gauge, "MiB", None),
    spec(
        names::CLIENT_NET_RX_BYTES_PER_S,
        MetricKind::Gauge,
        "B/s",
        None,
    ),
    spec(
        names::CLIENT_NET_TX_BYTES_PER_S,
        MetricKind::Gauge,
        "B/s",
        None,
    ),
    spec(
        names::CLIENT_SNAPSHOT_BYTES,
        MetricKind::Histogram,
        "B",
        None,
    ),
    spec(
        names::CLIENT_ENTITIES_REMOTE,
        MetricKind::Gauge,
        "count",
        None,
    ),
    spec(
        names::CLIENT_ENTITIES_DRAWN,
        MetricKind::Gauge,
        "count",
        None,
    ),
    spec(
        names::CLIENT_SPAWN_PINS_IN_FLIGHT,
        MetricKind::Gauge,
        "count",
        None,
    ),
    spec(
        names::CLIENT_SPAWN_PINS_LEAKED_TOTAL,
        MetricKind::Counter,
        "count",
        None,
    ),
    spec(
        names::CLIENT_SPAWN_LATENCY_MS,
        MetricKind::Histogram,
        "ms",
        None,
    ),
    spec(
        names::CLIENT_SCRIPT_CPU_US,
        MetricKind::Histogram,
        "us",
        None,
    ),
    spec(
        names::CLIENT_WRITE_BATCH_US,
        MetricKind::Histogram,
        "us",
        None,
    ),
    spec(
        names::CLIENT_WRITE_CALLS_TOTAL,
        MetricKind::Counter,
        "calls",
        None,
    ),
    spec(
        names::CLIENT_POSITION_LOG_ERRORS_TOTAL,
        MetricKind::Counter,
        "writes",
        None,
    ),
    spec(
        names::CLIENT_RECORD_DROPPED_TOTAL,
        MetricKind::Counter,
        "records",
        None,
    ),
    spec(
        names::CLIENT_RECORD_RING_RECORDS,
        MetricKind::Gauge,
        "records",
        None,
    ),
    spec(
        names::CLIENT_RECORD_CAP_BYTES,
        MetricKind::Gauge,
        "bytes",
        None,
    ),
    spec(
        names::CLIENT_OVERLAY_COST_US,
        MetricKind::Histogram,
        "us",
        None,
    ),
    spec(
        names::CLIENT_UI_PAINTS_TOTAL,
        MetricKind::Counter,
        "count",
        None,
    ),
    spec(
        names::CLIENT_UI_PAINTS_DROPPED_TOTAL,
        MetricKind::Counter,
        "count",
        None,
    ),
    spec(
        names::CLIENT_UI_COMPOSITES_TOTAL,
        MetricKind::Counter,
        "count",
        None,
    ),
    spec(
        names::CLIENT_UI_TEXTURE_OPENS_TOTAL,
        MetricKind::Counter,
        "count",
        None,
    ),
    spec(
        names::CLIENT_UI_TEXTURE_EVICTIONS_TOTAL,
        MetricKind::Counter,
        "count",
        None,
    ),
    spec(
        names::CLIENT_UI_RAM_WORKING_SET_MB,
        MetricKind::Gauge,
        "MiB",
        None,
    ),
    spec(
        names::CLIENT_UI_RAM_PRIVATE_MB,
        MetricKind::Gauge,
        "MiB",
        None,
    ),
    spec(
        names::SERVER_TICK_US,
        MetricKind::Histogram,
        "us",
        Some(super::PER_TICK_BOUNDS_US),
    ),
    spec(
        names::SERVER_STEP_RECEIVE_US,
        MetricKind::Histogram,
        "us",
        Some(super::PER_STEP_BOUNDS_US),
    ),
    spec(
        names::SERVER_STEP_SESSIONS_US,
        MetricKind::Histogram,
        "us",
        Some(super::PER_STEP_BOUNDS_US),
    ),
    spec(
        names::SERVER_STEP_SCRIPTS_US,
        MetricKind::Histogram,
        "us",
        Some(super::PER_STEP_BOUNDS_US),
    ),
    spec(
        names::SERVER_STEP_OWNERSHIP_US,
        MetricKind::Histogram,
        "us",
        Some(super::PER_STEP_BOUNDS_US),
    ),
    spec(
        names::SERVER_STEP_INTEREST_US,
        MetricKind::Histogram,
        "us",
        Some(super::PER_STEP_BOUNDS_US),
    ),
    spec(
        names::SERVER_STEP_MESSAGES_US,
        MetricKind::Histogram,
        "us",
        Some(super::PER_STEP_BOUNDS_US),
    ),
    spec(
        names::SERVER_STEP_SNAPSHOTS_US,
        MetricKind::Histogram,
        "us",
        Some(super::PER_STEP_BOUNDS_US),
    ),
    spec(
        names::SERVER_STEP_REST_US,
        MetricKind::Histogram,
        "us",
        Some(super::PER_STEP_BOUNDS_US),
    ),
    spec(
        names::SERVER_TICK_OVERRUNS_TOTAL,
        MetricKind::Counter,
        "ticks",
        None,
    ),
    spec(names::SERVER_TICK_RATE_HZ, MetricKind::Gauge, "Hz", None),
    spec(names::SERVER_PLAYERS, MetricKind::Gauge, "count", None),
    spec(names::SERVER_ENTITIES, MetricKind::Gauge, "count", None),
    spec(
        names::SERVER_NET_RX_BYTES_PER_S,
        MetricKind::Gauge,
        "B/s",
        None,
    ),
    spec(
        names::SERVER_NET_TX_BYTES_PER_S,
        MetricKind::Gauge,
        "B/s",
        None,
    ),
    spec(
        names::SERVER_NET_QUEUE_DEPTH,
        MetricKind::Gauge,
        "msgs",
        None,
    ),
    spec(names::SERVER_RAM_RSS_MB, MetricKind::Gauge, "MiB", None),
    spec(
        names::SERVER_SCRIPT_CPU_US_PER_TICK,
        MetricKind::Histogram,
        "us",
        None,
    ),
    spec(
        names::SERVER_RECORD_DROPPED_TOTAL,
        MetricKind::Counter,
        "records",
        None,
    ),
    spec(
        names::SERVER_RECORD_RING_RECORDS,
        MetricKind::Gauge,
        "records",
        None,
    ),
    spec(
        names::SERVER_RECORD_CAP_BYTES,
        MetricKind::Gauge,
        "bytes",
        None,
    ),
    spec(
        names::SERVER_VALIDATION_REJECTS_TOTAL,
        MetricKind::Counter,
        "updates",
        None,
    ),
    spec(
        names::SERVICES_LISTINGS_EXPIRED_TOTAL,
        MetricKind::Counter,
        "servers",
        None,
    ),
    spec(
        names::SERVICES_IMPLAUSIBLE_COUNTS_TOTAL,
        MetricKind::Counter,
        "heartbeats",
        None,
    ),
    spec(
        names::SERVICES_PASSWORD_HASHES,
        MetricKind::Gauge,
        "hashes",
        None,
    ),
    spec(
        names::SERVICES_HEARTBEAT_US,
        MetricKind::Histogram,
        "us",
        Some(super::PER_REQUEST_BOUNDS_US),
    ),
    spec(
        names::SERVICES_HEARTBEAT_ERRORS_TOTAL,
        MetricKind::Counter,
        "answers",
        None,
    ),
    spec(
        names::SERVICES_BROWSE_US,
        MetricKind::Histogram,
        "us",
        Some(super::PER_REQUEST_BOUNDS_US),
    ),
    spec(
        names::SERVICES_ERRORS_TOTAL,
        MetricKind::Counter,
        "answers",
        None,
    ),
    spec(
        names::SERVICES_PASSWORD_BUSY_TOTAL,
        MetricKind::Counter,
        "requests",
        None,
    ),
    spec(
        names::SERVICES_MAIL_QUEUED,
        MetricKind::Gauge,
        "mails",
        None,
    ),
    spec(names::SERVICES_MAIL_OLDEST_S, MetricKind::Gauge, "s", None),
    spec(names::SERVICES_DB_UP, MetricKind::Gauge, "-", None),
    spec(
        names::SERVICES_DB_CONNECTIONS_USED,
        MetricKind::Gauge,
        "connections",
        None,
    ),
    spec(
        names::SERVICES_PASS_ERRORS_TOTAL,
        MetricKind::Counter,
        "passes",
        None,
    ),
    spec(
        names::SERVICES_SESSIONS_REUSED_TOTAL,
        MetricKind::Counter,
        "sessions",
        None,
    ),
    spec(
        names::SERVICES_REPORTS_TAKEN_TOTAL,
        MetricKind::Counter,
        "reports",
        None,
    ),
    spec(
        names::SERVICES_REPORTS_REFUSED_TOTAL,
        MetricKind::Counter,
        "reports",
        None,
    ),
    spec(
        names::SERVICES_SERVERS_FLAGGED,
        MetricKind::Gauge,
        "servers",
        None,
    ),
    spec(
        names::SERVICES_TICKETS_REFUSED_TOTAL[0],
        MetricKind::Counter,
        "requests",
        None,
    ),
    spec(
        names::SERVICES_TICKETS_REFUSED_TOTAL[1],
        MetricKind::Counter,
        "requests",
        None,
    ),
    spec(
        names::SERVICES_TICKETS_REFUSED_TOTAL[2],
        MetricKind::Counter,
        "requests",
        None,
    ),
    spec(
        names::SERVER_EVENT_REJECTS_TOTAL,
        MetricKind::Counter,
        "events",
        None,
    ),
    spec(
        names::SERVER_COMMANDS_DENIED_TOTAL,
        MetricKind::Counter,
        "commands",
        None,
    ),
    spec(
        names::SERVER_ENTITY_CREATE_DENIED_TOTAL,
        MetricKind::Counter,
        "creations",
        None,
    ),
    spec(
        names::SERVER_ENTITIES_SPAWNED_TOTAL,
        MetricKind::Counter,
        "entities",
        None,
    ),
    spec(
        names::SERVER_CLIENT_TX_BYTES_PER_S,
        MetricKind::Histogram,
        "B/s",
        Some(super::BYTES_PER_S_BOUNDS),
    ),
    spec(
        names::SERVER_CLIENT_BUDGET_BYTES_PER_S,
        MetricKind::Gauge,
        "B/s",
        None,
    ),
    spec(
        names::SERVER_SNAPSHOT_RECORDS_DROPPED_TOTAL,
        MetricKind::Counter,
        "records",
        None,
    ),
    spec(
        names::SERVER_SNAPSHOTS_SKIPPED_TOTAL,
        MetricKind::Counter,
        "snapshots",
        None,
    ),
    spec(
        names::SERVER_DATAGRAMS_DROPPED_TOTAL,
        MetricKind::Counter,
        "datagrams",
        None,
    ),
];

enum EntryValue {
    Counter(Counter),
    Gauge(Gauge),
    Histogram(Histogram),
}

struct Entry {
    name: &'static str,
    value: EntryValue,
}

impl Entry {
    fn sample(&self) -> Sample {
        match self.value {
            EntryValue::Counter(counter) => Sample::Counter {
                name: self.name,
                value: counter.get(),
            },
            EntryValue::Gauge(gauge) => Sample::Gauge {
                name: self.name,
                value: gauge.get(),
            },
            EntryValue::Histogram(histogram) => Sample::Histogram {
                name: self.name,
                histogram: histogram.snapshot(),
            },
        }
    }
}

/// The process metrics registry.
///
/// Registration allocates the atomic cell and leaks it so handles can be
/// `Copy` and `'static`; recording never locks or allocates. Registration and
/// snapshots take a short mutex that no writer ever touches.
pub struct Registry {
    entries: Arc<Mutex<Vec<Entry>>>,
}

/// Reads the metrics of a [`Registry`], and can neither register nor change one.
#[derive(Clone)]
pub struct MetricsReader {
    entries: Arc<Mutex<Vec<Entry>>>,
}

impl MetricsReader {
    /// The same as [`Registry::snapshot`].
    pub fn snapshot(&self, out: &mut Vec<Sample>) {
        let entries = lock(&self.entries);
        out.clear();
        out.reserve(entries.len());
        out.extend(entries.iter().map(Entry::sample));
    }
}

impl Registry {
    /// Create an empty registry.
    pub fn new() -> Self {
        Self {
            entries: Arc::default(),
        }
    }

    /// Register a counter named `name`, or return [`Error::DuplicateMetric`]
    /// when the name is already registered.
    pub fn counter(&self, name: &'static str) -> Result<Counter> {
        let mut entries = self.lock();
        let position = self.find_position(&entries, name)?;
        let cell: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(0)));
        let counter = Counter { cell };
        entries.insert(
            position,
            Entry {
                name,
                value: EntryValue::Counter(counter),
            },
        );
        Ok(counter)
    }

    /// Register a gauge named `name`, or return [`Error::DuplicateMetric`].
    pub fn gauge(&self, name: &'static str) -> Result<Gauge> {
        let mut entries = self.lock();
        let position = self.find_position(&entries, name)?;
        let cell: &'static AtomicI64 = Box::leak(Box::new(AtomicI64::new(0)));
        let gauge = Gauge { cell };
        entries.insert(
            position,
            Entry {
                name,
                value: EntryValue::Gauge(gauge),
            },
        );
        Ok(gauge)
    }

    /// Register a histogram named `name` with sorted finite `bounds`, or
    /// return [`Error::DuplicateMetric`] / [`Error::InvalidMetricBounds`].
    pub fn histogram(&self, name: &'static str, bounds: &'static [u64]) -> Result<Histogram> {
        let mut entries = self.lock();
        let position = self.find_position(&entries, name)?;
        if bounds.len() > BUCKET_SLOTS - 1 || bounds.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(Error::InvalidMetricBounds(name));
        }
        let buckets = [const { AtomicU64::new(0) }; BUCKET_SLOTS];
        let inner: &'static HistogramInner = Box::leak(Box::new(HistogramInner {
            bounds,
            buckets,
            sum: AtomicU64::new(0),
            count: AtomicU64::new(0),
            max: AtomicU64::new(0),
        }));
        let histogram = Histogram { inner };
        entries.insert(
            position,
            Entry {
                name,
                value: EntryValue::Histogram(histogram),
            },
        );
        Ok(histogram)
    }

    /// Copy every registered metric into `out` (replacing its contents) in the
    /// fixed table order, with any other name after it in name order.
    pub fn snapshot(&self, out: &mut Vec<Sample>) {
        self.reader().snapshot(out);
    }

    /// A handle for whoever shows the metrics. It also sees the ones registered later.
    pub fn reader(&self) -> MetricsReader {
        MetricsReader {
            entries: Arc::clone(&self.entries),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Entry>> {
        lock(&self.entries)
    }

    fn find_position(&self, entries: &[Entry], name: &'static str) -> Result<usize> {
        let key = order_key(name);
        match entries.binary_search_by(|entry| order_key(entry.name).cmp(&key)) {
            Ok(_) => Err(Error::DuplicateMetric(name)),
            Err(position) => Ok(position),
        }
    }
}

impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

fn lock(entries: &Mutex<Vec<Entry>>) -> MutexGuard<'_, Vec<Entry>> {
    entries.lock().unwrap_or_else(PoisonError::into_inner)
}

fn order_key(name: &str) -> (usize, &str) {
    let index = METRIC_TABLE
        .iter()
        .position(|spec| spec.name == name)
        .unwrap_or(usize::MAX);
    (index, name)
}
