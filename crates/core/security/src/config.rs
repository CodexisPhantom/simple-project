//! Documented defaults for every security control.
//!
//! [`Limits`] is the one place the crate's TTLs, cache sizes, rate defaults
//! and message-size ceilings live so no later module carries a second copy.
//! Wire caps stay in `sixm_proto::limits` and are read through the accessors
//! here, never restated as fields.

use sixm_proto::limits::{
    MAX_CONTROL_FRAME, MAX_DATAGRAM_PAYLOAD, MAX_EVENT_FIELD_NAME, MAX_EVENT_FIELDS,
    MAX_EVENT_PAYLOAD, MAX_NAME_BYTES,
};

use crate::token::clock_skew_secs;

/// The crate's documented defaults: TTLs, cache sizes, rate defaults and
/// message ceilings.
///
/// Every field is serialisable from the `[security]` section of `config.toml`
/// through `sixm_common::config::load_section`; an absent field falls back to
/// the default documented on the field.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct Limits {
    /// Session token lifetime in seconds; default **900** (15 minutes,
    /// security.md §7.1).
    pub session_token_ttl_secs: u64,
    /// Clock-skew allowance for a session token in seconds; default **60**
    /// (`min(60 s, lifetime / 6)`, security.md §7.1).
    pub session_token_skew_secs: u64,
    /// Join ticket lifetime in seconds; default **60** (security.md §7.2).
    pub join_ticket_ttl_secs: u64,
    /// Clock-skew allowance for a join ticket in seconds; default **10**
    /// (security.md §7.1, §7.2).
    pub join_ticket_skew_secs: u64,
    /// Maximum live entries in the ticket nonce redemption cache; default
    /// **4096** (security.md §7.2).
    pub redemption_cache_capacity: usize,
    /// Interval between sweeps of expired redemption entries in seconds;
    /// default **120** (`2 x` the 60 s ticket lifetime, security.md §7.2).
    pub redemption_sweep_secs: u64,
    /// Default sustained rate for one declared event on one client, in
    /// messages per second; default **8** (security.md §5.1).
    pub event_rate_per_sec: u32,
    /// Default burst for one declared event on one client; default **16**
    /// (`2 x` the 8/s rate, security.md §5.1).
    pub event_burst: u32,
    /// Sustained rate for all inbound events from one client, in messages per
    /// second; default **64** (security.md §5.1).
    pub client_event_rate_per_sec: u32,
    /// Burst for all inbound events from one client; default **128**
    /// (security.md §5.1).
    pub client_event_burst: u32,
    /// Bytes of state that the writes of one client may send to those who see it, per second;
    /// default **262144** (256 KiB, security.md §5.1).
    pub client_state_bytes_per_sec: u32,
    /// The same at once; default **524288** (security.md §5.1).
    pub client_state_bytes_burst: u32,
    /// Rate violations from one client within `violation_window_secs` before
    /// a disconnect; default **64** (security.md §5.1).
    pub rate_violation_limit: u32,
    /// Schema violations from one client within `violation_window_secs`
    /// before a disconnect; default **16** (security.md §5.1).
    pub schema_violation_limit: u32,
    /// Window for counting client violations in seconds; default **60**
    /// (security.md §5.1).
    pub violation_window_secs: u64,
    /// Minimum interval between audit records for one `(kind, subject)` key,
    /// in seconds; default **5** (security.md §3 Data).
    pub audit_interval_secs: u64,
    /// Idle age after which an untouched rate bucket is swept, in seconds;
    /// default **60** (initial, tune in M9).
    pub rate_bucket_idle_secs: u64,
    /// Serialized payload ceiling for one declared event, in bytes; default
    /// **1024** (1 KiB, security.md §5.1). This one and the two below can only
    /// lower the protocol caps, never raise them.
    pub max_event_payload_bytes: usize,
    /// Maximum fields in one event payload; default **32** (security.md
    /// §5.1).
    pub max_event_fields: usize,
    /// Maximum length of one event field name in bytes; default **64**
    /// (security.md §5.1).
    pub max_event_field_name_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            session_token_ttl_secs: 900,
            session_token_skew_secs: clock_skew_secs(900),
            join_ticket_ttl_secs: 60,
            join_ticket_skew_secs: clock_skew_secs(60),
            redemption_cache_capacity: 4096,
            redemption_sweep_secs: 120,
            event_rate_per_sec: 8,
            event_burst: 16,
            client_event_rate_per_sec: 64,
            client_event_burst: 128,
            client_state_bytes_per_sec: 256 << 10,
            client_state_bytes_burst: 512 << 10,
            rate_violation_limit: 64,
            schema_violation_limit: 16,
            violation_window_secs: 60,
            audit_interval_secs: 5,
            rate_bucket_idle_secs: 60,
            max_event_payload_bytes: MAX_EVENT_PAYLOAD,
            max_event_fields: MAX_EVENT_FIELDS,
            max_event_field_name_bytes: MAX_EVENT_FIELD_NAME,
        }
    }
}

impl Limits {
    /// Hard cap on one control-stream frame in bytes, owned by
    /// `sixm_proto::limits`.
    pub const fn max_control_frame(&self) -> usize {
        MAX_CONTROL_FRAME
    }

    /// Maximum length of a control name in bytes, owned by
    /// `sixm_proto::limits`.
    pub const fn max_name_bytes(&self) -> usize {
        MAX_NAME_BYTES
    }

    /// Maximum QUIC datagram payload in bytes, owned by `sixm_proto::limits`.
    pub const fn max_datagram_payload(&self) -> usize {
        MAX_DATAGRAM_PAYLOAD
    }
}

#[cfg(test)]
mod tests {
    use super::Limits;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

    fn temp_config(suffix: &str) -> PathBuf {
        let id = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "sixm-security-limits-{}-{id}-{suffix}.toml",
            std::process::id()
        ))
    }

    fn parse_section(text: &str, suffix: &str) -> Limits {
        let path = temp_config(suffix);
        std::fs::write(&path, text).expect("write temp config");
        let parsed = sixm_common::config::load_section(&path, "security");
        std::fs::remove_file(&path).ok();
        parsed.expect("parse [security] section")
    }

    #[test]
    fn parsed_defaults_match_the_documented_values() {
        let parsed = parse_section("[security]\n", "defaults");
        let defaults = Limits::default();
        assert_eq!(parsed, defaults);

        assert_eq!(parsed.session_token_ttl_secs, 900);
        assert_eq!(parsed.session_token_skew_secs, 60);
        assert_eq!(parsed.join_ticket_ttl_secs, 60);
        assert_eq!(parsed.join_ticket_skew_secs, 10);
        assert_eq!(parsed.redemption_cache_capacity, 4096);
        assert_eq!(parsed.redemption_sweep_secs, 120);
        assert_eq!(parsed.event_rate_per_sec, 8);
        assert_eq!(parsed.event_burst, 16);
        assert_eq!(parsed.client_event_rate_per_sec, 64);
        assert_eq!(parsed.client_event_burst, 128);
        assert_eq!(parsed.client_state_bytes_per_sec, 262_144);
        assert_eq!(parsed.client_state_bytes_burst, 524_288);
        assert_eq!(parsed.rate_violation_limit, 64);
        assert_eq!(parsed.schema_violation_limit, 16);
        assert_eq!(parsed.violation_window_secs, 60);
        assert_eq!(parsed.audit_interval_secs, 5);
        assert_eq!(parsed.rate_bucket_idle_secs, 60);
        assert_eq!(parsed.max_event_payload_bytes, 1024);
        assert_eq!(parsed.max_event_fields, 32);
        assert_eq!(parsed.max_event_field_name_bytes, 64);
    }

    #[test]
    fn partial_section_overrides_only_the_named_fields() {
        let parsed = parse_section(
            "[security]\nevent_rate_per_sec = 12\nredemption_cache_capacity = 256\n",
            "partial",
        );
        assert_eq!(parsed.event_rate_per_sec, 12);
        assert_eq!(parsed.redemption_cache_capacity, 256);
        assert_eq!(parsed.event_burst, 16);
        assert_eq!(parsed.join_ticket_ttl_secs, 60);
    }

    #[test]
    fn missing_section_returns_defaults() {
        let parsed = parse_section("schema = 1\n", "absent");
        assert_eq!(parsed, Limits::default());
        let missing_path = temp_config("missing");
        assert!(
            sixm_common::config::load_section::<Limits>(Path::new(&missing_path), "security")
                .is_err()
        );
    }

    #[test]
    fn wire_caps_are_read_from_sixm_proto_limits() {
        let limits = Limits::default();
        assert_eq!(limits.max_control_frame(), sixm_proto::MAX_CONTROL_FRAME);
        assert_eq!(limits.max_name_bytes(), sixm_proto::MAX_NAME_BYTES);
        assert_eq!(
            limits.max_datagram_payload(),
            sixm_proto::MAX_DATAGRAM_PAYLOAD
        );
    }
}
