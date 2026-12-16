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

#[cfg(test)]
mod tests {
    use super::{
        MAX_CONTROL_FRAME, MAX_DATAGRAM_PAYLOAD, MAX_NAME_BYTES, MAX_RECORDS_PER_DATAGRAM,
        TARGET_DATAGRAM_PAYLOAD,
    };

    #[test]
    fn limits_match_networking_plan() {
        assert_eq!(MAX_DATAGRAM_PAYLOAD, 1152);
        assert_eq!(TARGET_DATAGRAM_PAYLOAD, 640);
        assert_eq!(MAX_CONTROL_FRAME, 4096);
        assert_eq!(MAX_NAME_BYTES, 64);
    }

    #[test]
    fn records_per_datagram_fit_the_target_payload() {
        let smallest_record_bits = 24;
        let snapshot_header_bits = 80;
        let budget_bits = TARGET_DATAGRAM_PAYLOAD * 8 - snapshot_header_bits;
        assert_eq!(MAX_RECORDS_PER_DATAGRAM, budget_bits / smallest_record_bits);
    }
}
