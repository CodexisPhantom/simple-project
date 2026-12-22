#![no_main]

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use sixm_security::{JOIN_TICKET_LEN, KeySet, RegisteredKid, SigningKey, TicketClaims};

const KID: RegisteredKid = RegisteredKid(1);

static KEY: LazyLock<SigningKey> = LazyLock::new(|| SigningKey::from_seed(&[7; 32]));
static KEYS: LazyLock<KeySet<RegisteredKid>> = LazyLock::new(|| {
    let mut keys = KeySet::new();
    keys.insert(KID, KEY.public_key()).expect("empty set");
    keys
});

// Fuzz target 2 (security.md §6): arbitrary bytes as a join ticket.
//
// Decoding must never panic. Random bytes almost never carry a valid signature, so the same input is
// also signed and must then come back unchanged whatever its fields hold.
fuzz_target!(|data: &[u8]| {
    let _ = TicketClaims::verify(data, &KEYS, &[0; 32], 0, 10);

    let Some((body, _)) = data.split_first_chunk::<{ JOIN_TICKET_LEN - 64 - 3 }>() else {
        return;
    };
    let mut ticket = [0; JOIN_TICKET_LEN];
    ticket[0] = 1;
    ticket[1..3].copy_from_slice(&KID.0.to_le_bytes());
    ticket[3..JOIN_TICKET_LEN - 64].copy_from_slice(body);
    let signature = KEY.sign(&ticket[..JOIN_TICKET_LEN - 64]);
    ticket[JOIN_TICKET_LEN - 64..].copy_from_slice(&signature);

    // The clock stands at the signed issue time, so only the expiry can refuse it.
    let (issued_at, _) = body.split_first_chunk().expect("longer than 8 bytes");
    let now = u64::from_le_bytes(*issued_at);
    let mut own_key = [0; 32];
    own_key.copy_from_slice(&ticket[67..99]);
    if let Ok(claims) = TicketClaims::verify(&ticket, &KEYS, &own_key, now, 10) {
        assert_eq!(claims.encode(&KEY), ticket);
    }
});
