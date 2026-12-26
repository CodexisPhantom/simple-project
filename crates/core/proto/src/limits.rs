//! Protocol limits shared by both ends.

/// Hard cap for one QUIC datagram payload (networking.md §2.2: 1200 B
/// minus 48 B held back for a future extension). Clamped at runtime to
/// `quinn`'s negotiated `max_datagram_size()`.
pub const MAX_DATAGRAM_PAYLOAD: usize = 1152;

/// Initial target for one snapshot datagram (networking.md §2.2, tune in M9).
pub const TARGET_DATAGRAM_PAYLOAD: usize = 640;

/// Maximum records one datagram may carry. Derived from the target payload:
/// a 10-byte snapshot header leaves 630 B, and the smallest record (an idle
/// ped, 24 bits) is 3 B, so 210 records fit. A decoder rejects a count above
/// this before walking the record list.
pub const MAX_RECORDS_PER_DATAGRAM: usize = 210;

/// Maximum length of one length-prefixed control frame before decode
/// (networking.md §2.4).
pub const MAX_CONTROL_FRAME: usize = 4096;

/// Maximum length in bytes of a name carried inside a control frame
/// (networking.md §2.4: a `PlayerJoined` name is a `String` on the wire and
/// must be bounded before decode, not after).
pub const MAX_NAME_BYTES: usize = 64;

/// Maximum serialized payload of one net event in bytes (security.md §5.1).
pub const MAX_EVENT_PAYLOAD: usize = 1024;

/// Maximum fields in one net event payload (security.md §5.1).
pub const MAX_EVENT_FIELDS: usize = 32;

/// Maximum length in bytes of one net event field name, dots included
/// (security.md §5.1).
pub const MAX_EVENT_FIELD_NAME: usize = 64;

/// Maximum elements in one list field of a net event (scripting.md §8).
pub const MAX_EVENT_LIST: usize = 64;

/// Maximum levels in a net event field name: `a.b.c.d` is the deepest one, and
/// it travels as three nested tables (security.md §3 Data).
pub const MAX_EVENT_DEPTH: usize = 4;

/// Maximum size in bytes of one replicated value of a state bag, as
/// [`BagValue::size`](crate::BagValue::size) counts it (scripting.md §10.4).
pub const MAX_BAG_VALUE: usize = 1024;

/// Replicated convars of a server. A join says each of them (scripting.md §10.6).
pub const MAX_REPLICATED_CONVARS: usize = 256;

/// Longest value of a replicated convar in bytes. One goes to every player at each change.
pub const MAX_REPLICATED_CONVAR_BYTES: usize = 1024;

/// Control messages that may wait for one client, on either end. A join says that many at once: a
/// name and a spawn for each of the 2048 entities a world holds, and three times as much again for
/// what scripts keep about them.
pub const MAX_CONTROL_BACKLOG: usize = 16_384;

#[cfg(test)]
mod tests {
    use super::{
        MAX_CONTROL_FRAME, MAX_DATAGRAM_PAYLOAD, MAX_EVENT_DEPTH, MAX_EVENT_FIELD_NAME,
        MAX_EVENT_FIELDS, MAX_EVENT_LIST, MAX_EVENT_PAYLOAD, MAX_NAME_BYTES,
        MAX_RECORDS_PER_DATAGRAM, TARGET_DATAGRAM_PAYLOAD,
    };

    #[test]
    fn limits_match_networking_plan() {
        assert_eq!(MAX_DATAGRAM_PAYLOAD, 1152);
        assert_eq!(TARGET_DATAGRAM_PAYLOAD, 640);
        assert_eq!(MAX_CONTROL_FRAME, 4096);
        assert_eq!(MAX_NAME_BYTES, 64);
    }

    #[test]
    fn event_limits_match_the_security_plan() {
        assert_eq!(MAX_EVENT_PAYLOAD, 1024);
        assert_eq!(MAX_EVENT_FIELDS, 32);
        assert_eq!(MAX_EVENT_FIELD_NAME, 64);
        assert_eq!(MAX_EVENT_LIST, 64);
        assert_eq!(MAX_EVENT_DEPTH, 4);
    }

    #[test]
    fn records_per_datagram_fit_the_target_payload() {
        let smallest_record_bits = 24;
        let snapshot_header_bits = 80;
        let budget_bits = TARGET_DATAGRAM_PAYLOAD * 8 - snapshot_header_bits;
        assert_eq!(MAX_RECORDS_PER_DATAGRAM, budget_bits / smallest_record_bits);
    }
}
