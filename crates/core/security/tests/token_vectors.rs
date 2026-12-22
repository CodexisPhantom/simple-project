//! Known-answer vectors for the Ed25519 primitive and the signed envelope.
//!
//! The vectors were produced with OpenSSL, not with this crate, so a change in
//! what is signed or in the byte layout cannot pass by changing both sides.

use sixm_security::{
    EnvelopeLayout, Error, KeyPurpose, KeySet, MAX_CLOCK_SKEW_SECS, PublicKey, RegisteredKid,
    SIGNATURE_LEN, SigningKey, Validity, verify_detached,
};

/// RFC 8032 §7.1, TEST 2.
const SEED: &str = "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb";
const PUBLIC_KEY: &str = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c";
const MESSAGE: &[u8] = &[0x72];
const SIGNATURE: &str = "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da\
                         085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00";

/// `openssl pkey -pubout -outform DER | sha256sum` of the key above.
const FINGERPRINT: &str = "deb2ded39dc26fce0e6085b6fc34bf6b5941913bbfe2ea614113cff9e004c170";

/// Version 1, kid 0x0102, issued 1 700 000 000, expires 1 700 000 900, then the
/// four body bytes `body`; the signature is OpenSSL's over those 23 bytes.
const ENVELOPE_SIGNED: &str = "01020100f153650000000084f4536500000000626f6479";
const ENVELOPE_SIGNATURE: &str = "897f2ecb1ce918f93093104e88f4078133f692f655a0aeb7e240fb3879fa8795\
                                  e6ce0f8340a81b9ee0d148e86c1242194d64af36e0031ca739bc44315902c10f";

const KID: RegisteredKid = RegisteredKid(0x0102);
const ISSUED_AT: u64 = 1_700_000_000;
const EXPIRES_AT: u64 = 1_700_000_900;
const BODY_AT: usize = 19;
const LEN: usize = 23 + SIGNATURE_LEN;
const LAYOUT: EnvelopeLayout<LEN> = EnvelopeLayout::new(3);

fn hex<const N: usize>(text: &str) -> [u8; N] {
    assert_eq!(text.len(), 2 * N, "vector length");
    std::array::from_fn(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).expect("hex digit"))
}

fn signing_key() -> SigningKey {
    SigningKey::from_seed(&hex(SEED))
}

fn trusted() -> KeySet<RegisteredKid> {
    let mut keys = KeySet::new();
    keys.insert(KID, PublicKey::from_bytes(&hex(PUBLIC_KEY)).unwrap())
        .unwrap();
    keys
}

fn envelope() -> [u8; LEN] {
    let mut bytes = [0; LEN];
    bytes[..23].copy_from_slice(&hex::<23>(ENVELOPE_SIGNED));
    bytes[23..].copy_from_slice(&hex::<64>(ENVELOPE_SIGNATURE));
    bytes
}

#[test]
fn rfc_8032_vector_signs_and_verifies() {
    let key = signing_key();
    assert_eq!(key.public_key().as_bytes(), &hex::<32>(PUBLIC_KEY));
    assert_eq!(key.sign(MESSAGE), hex::<64>(SIGNATURE));
    verify_detached(&hex(PUBLIC_KEY), MESSAGE, &hex(SIGNATURE)).unwrap();
}

#[test]
fn one_flipped_bit_anywhere_is_an_invalid_signature() {
    let (key, signature) = (hex::<32>(PUBLIC_KEY), hex::<64>(SIGNATURE));
    let refused = Err(Error::InvalidSignature);

    for bit in 0..8 {
        assert_eq!(
            verify_detached(&key, &[MESSAGE[0] ^ (1 << bit)], &signature),
            refused
        );
    }
    for bit in 0..8 * signature.len() {
        let mut flipped = signature;
        flipped[bit / 8] ^= 1 << (bit % 8);
        assert_eq!(verify_detached(&key, MESSAGE, &flipped), refused, "{bit}");
    }
    // Some flips leave the curve and some land on another valid key: the
    // caller sees the same error for both.
    for bit in 0..8 * key.len() {
        let mut flipped = key;
        flipped[bit / 8] ^= 1 << (bit % 8);
        assert_eq!(
            verify_detached(&flipped, MESSAGE, &signature),
            refused,
            "{bit}"
        );
    }
}

#[test]
fn fingerprint_and_key_id_match_the_openssl_spki_digest() {
    let key = PublicKey::from_bytes(&hex(PUBLIC_KEY)).unwrap();
    assert_eq!(key.fingerprint().to_string(), FINGERPRINT);
    assert_eq!(key.key_id().to_string(), FINGERPRINT[..16]);
}

#[test]
fn envelope_matches_the_golden_bytes_both_ways() {
    let mut sealed = [0; LEN];
    sealed[BODY_AT..BODY_AT + 4].copy_from_slice(b"body");
    let validity = Validity {
        issued_at: ISSUED_AT,
        expires_at: EXPIRES_AT,
    };
    LAYOUT.seal(&mut sealed, KID, validity, &signing_key());
    assert_eq!(sealed, envelope());

    let opened = LAYOUT
        .open(&sealed, &trusted(), KeyPurpose::Auth, ISSUED_AT, 0)
        .unwrap();
    assert_eq!(opened.kid(), KID);
    assert_eq!(opened.validity(), validity);
    assert_eq!(&opened.field::<4>(BODY_AT), b"body");
}

#[test]
fn signature_covers_exactly_the_bytes_before_it() {
    let bytes = envelope();
    let (signed, signature) = bytes.split_at(LEN - SIGNATURE_LEN);
    let signature = signature.try_into().unwrap();
    let keys = trusted();
    keys.verify(KID, signed, signature).unwrap();

    // The version byte is the type tag, so it has to be inside the signature.
    let mut retagged = signed.to_vec();
    retagged[0] = 2;
    assert_eq!(
        keys.verify(KID, &retagged, signature),
        Err(Error::InvalidSignature)
    );

    // A domain-separation prefix would make this the signed message instead.
    for domain in 0..=u8::MAX {
        let prefixed = [&[domain], signed].concat();
        assert_eq!(
            keys.verify(KID, &prefixed, signature),
            Err(Error::InvalidSignature)
        );
    }
}

#[test]
fn every_flipped_envelope_bit_is_refused() {
    let keys = trusted();
    for bit in 0..8 * LEN {
        let mut bytes = envelope();
        bytes[bit / 8] ^= 1 << (bit % 8);
        let error = LAYOUT
            .open(&bytes, &keys, KeyPurpose::Auth, ISSUED_AT, 0)
            .unwrap_err();
        let expected = match bit / 8 {
            0 => Error::UnsupportedVersion {
                expected: 1,
                actual: bytes[0],
            },
            1 | 2 => Error::UnknownKid(RegisteredKid(u16::from_le_bytes([bytes[1], bytes[2]]))),
            _ => Error::InvalidSignature,
        };
        assert_eq!(error, expected, "bit {bit}");
    }
}

#[test]
fn wrong_length_is_refused_before_any_field_is_read() {
    let mut long = envelope().to_vec();
    long.push(0);
    for bytes in [&[][..], &long[..LEN - 1], &long] {
        assert_eq!(
            LAYOUT
                .open(bytes, &trusted(), KeyPurpose::Auth, ISSUED_AT, 0)
                .unwrap_err(),
            Error::WrongLength {
                expected: LEN,
                actual: bytes.len()
            }
        );
    }
}

#[test]
fn expiry_is_pinned_around_the_skew_allowance() {
    let (bytes, keys) = (envelope(), trusted());
    let open = |now| LAYOUT.open(&bytes, &keys, KeyPurpose::Auth, now, MAX_CLOCK_SKEW_SECS);
    open(EXPIRES_AT + 59).unwrap();
    assert_eq!(
        open(EXPIRES_AT + 61).unwrap_err(),
        Error::Expired {
            expires_at: EXPIRES_AT,
            now: EXPIRES_AT + 61
        }
    );
}

#[test]
fn a_forged_expired_envelope_reports_the_signature() {
    let mut bytes = envelope();
    bytes[LEN - 1] ^= 1;
    assert_eq!(
        LAYOUT
            .open(
                &bytes,
                &trusted(),
                KeyPurpose::Auth,
                u64::MAX,
                MAX_CLOCK_SKEW_SECS
            )
            .unwrap_err(),
        Error::InvalidSignature
    );
}
