#![no_main]

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use sixm_security::{KeySet, RegisteredKid, SESSION_TOKEN_LEN, SessionClaims, SigningKey};

const KID: RegisteredKid = RegisteredKid(1);

static KEY: LazyLock<SigningKey> = LazyLock::new(|| SigningKey::from_seed(&[7; 32]));
static KEYS: LazyLock<KeySet<RegisteredKid>> = LazyLock::new(|| {
    let mut keys = KeySet::new();
    keys.insert(KID, KEY.public_key()).expect("empty set");
    keys
});

// Fuzz target 1 (security.md §6): arbitrary bytes as a session token.
//
// Decoding must never panic. Random bytes almost never carry a valid signature, so the same input is
// also signed and must then come back unchanged whatever its fields hold.
fuzz_target!(|data: &[u8]| {
    let _ = SessionClaims::verify(data, &KEYS, 0, 60);

    let Some((body, _)) = data.split_first_chunk::<{ SESSION_TOKEN_LEN - 64 - 3 }>() else {
        return;
    };
    let mut token = [0; SESSION_TOKEN_LEN];
    token[0] = 1;
    token[1..3].copy_from_slice(&KID.0.to_le_bytes());
    token[3..SESSION_TOKEN_LEN - 64].copy_from_slice(body);
    let signature = KEY.sign(&token[..SESSION_TOKEN_LEN - 64]);
    token[SESSION_TOKEN_LEN - 64..].copy_from_slice(&signature);

    // The clock stands at the signed issue time, so only the expiry can refuse it.
    let (issued_at, _) = body.split_first_chunk().expect("longer than 8 bytes");
    let now = u64::from_le_bytes(*issued_at);
    if let Ok(claims) = SessionClaims::verify(&token, &KEYS, now, 60) {
        assert_eq!(claims.encode(&KEY), token);
    }
});
