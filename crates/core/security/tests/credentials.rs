//! Known-answer vectors and refusals of the session token, the join ticket and
//! the license certificate.
//!
//! The signed bytes were written by hand from the tables of security.md §7.1,
//! §7.2 and services.md §3.1, and signed with OpenSSL, not with this crate.

use sixm_security::{
    Error, JOIN_TICKET_LEN, KeyPurpose, KeySet, LICENSE_CERTIFICATE_LEN, LicenseCertificate,
    LicenseClaims, RedemptionCache, RegisteredKid, ReplayError, SESSION_TOKEN_LEN, SessionClaims,
    SigningKey, TicketClaims, Validity,
};

/// RFC 8032 §7.1, TEST 2.
const SEED: &str = "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb";

const SESSION: &str = "01020100f153650000000084f4536500000000\
    101112131415161718191a1b1c1d1e1f202122232425262728292a2b2c2d2e2f\
    c4dbb386fe861b824d72094cc9f8e097938f61e737e108ff69c4f0e67d218413\
    55e14c1953e9aa47afe11c50bd23dc0912f1db6297994ad5b85a6709059a1002";
const TICKET: &str = "01020100f15365000000003cf1536500000000\
    303132333435363738393a3b3c3d3e3f101112131415161718191a1b1c1d1e1f\
    202122232425262728292a2b2c2d2e2f\
    404142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f\
    233518bf97115a0e65c8843b40bd1c64841b821802506c215709710134784751\
    75e3421dffc59f8365de7e4813de8b07cc21a181fd29283ba47d3522dac4bd01";
const LICENSE: &str = "010180606162636465666768696a6b6c6d6e6f\
    404142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f\
    00f1536500000000802435670000000040000000\
    dafbfa8af9048bf6e1e5eed97a6a933e0e1705ebb8d26f1fd180486c924b944d\
    8dd3a76c6e5dbcddab0f0e64c29aae7b4ee28c65b8a5d30cc2210fa4d79d380d";

const AUTH_KID: RegisteredKid = RegisteredKid(0x0102);
const LICENSE_KID: RegisteredKid = RegisteredKid(0x8001);
const ISSUED_AT: u64 = 1_700_000_000;
const TOKEN_EXPIRY: u64 = ISSUED_AT + 900;
const TICKET_EXPIRY: u64 = ISSUED_AT + 60;
const LICENSE_EXPIRY: u64 = 1_731_536_000;
/// `min(60 s, lifetime / 6)` of each artifact (security.md §7.1).
const TOKEN_SKEW: u64 = 60;
const TICKET_SKEW: u64 = 10;

fn hex<const N: usize>(text: &str) -> [u8; N] {
    assert_eq!(text.len(), 2 * N, "vector length");
    std::array::from_fn(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).expect("hex digit"))
}

/// `N` consecutive bytes from `start`, the filler the vectors use.
fn run<const N: usize>(start: u8) -> [u8; N] {
    std::array::from_fn(|i| start + i as u8)
}

fn id(start: u8) -> u128 {
    u128::from_le_bytes(run(start))
}

fn key() -> SigningKey {
    SigningKey::from_seed(&hex(SEED))
}

fn trusting(kid: RegisteredKid) -> KeySet<RegisteredKid> {
    let mut keys = KeySet::new();
    keys.insert(kid, key().public_key()).expect("empty set");
    keys
}

fn trusting_both_purposes() -> KeySet<RegisteredKid> {
    let mut keys = KeySet::new();
    keys.insert(AUTH_KID, key().public_key())
        .expect("empty set");
    keys.insert(LICENSE_KID, key().public_key())
        .expect("empty set");
    keys
}

fn validity(expires_at: u64) -> Validity {
    Validity {
        issued_at: ISSUED_AT,
        expires_at,
    }
}

fn session() -> SessionClaims {
    SessionClaims {
        kid: AUTH_KID,
        validity: validity(TOKEN_EXPIRY),
        account: id(0x10),
        session: id(0x20),
    }
}

fn ticket() -> TicketClaims {
    TicketClaims {
        kid: AUTH_KID,
        validity: validity(TICKET_EXPIRY),
        nonce: id(0x30),
        account: id(0x10),
        session: id(0x20),
        server_key: run(0x40),
    }
}

fn license() -> LicenseClaims {
    LicenseClaims {
        kid: LICENSE_KID,
        validity: validity(LICENSE_EXPIRY),
        license: id(0x60),
        server_key: run(0x40),
        max_players: 64,
    }
}

fn open_session(bytes: &[u8], now: u64) -> Result<SessionClaims, Error> {
    SessionClaims::verify(bytes, &trusting(AUTH_KID), now, TOKEN_SKEW)
}

fn open_ticket(bytes: &[u8], now: u64) -> Result<TicketClaims, Error> {
    TicketClaims::verify(bytes, &trusting(AUTH_KID), &run(0x40), now, TICKET_SKEW)
}

fn open_license(bytes: &[u8], now: u64) -> Result<LicenseClaims, Error> {
    LicenseClaims::verify(bytes, &trusting(LICENSE_KID), &run(0x40), now)
}

#[test]
fn each_format_matches_its_vector_both_ways() {
    let bytes = hex::<115>(SESSION);
    assert_eq!(session().encode(&key()), bytes);
    assert_eq!(open_session(&bytes, ISSUED_AT), Ok(session()));

    let bytes = hex::<163>(TICKET);
    assert_eq!(ticket().encode(&key()), bytes);
    assert_eq!(open_ticket(&bytes, ISSUED_AT), Ok(ticket()));

    let bytes = hex::<135>(LICENSE);
    assert_eq!(license().encode(&key()), bytes);
    assert_eq!(open_license(&bytes, ISSUED_AT), Ok(license()));
}

/// The offsets are the documents', written out again on purpose.
#[test]
fn each_field_sits_at_its_documented_offset() {
    let window = |expires_at: u64| [ISSUED_AT.to_le_bytes(), expires_at.to_le_bytes()].concat();

    let token = hex::<115>(SESSION);
    assert_eq!((token[0], &token[1..3]), (1, &[0x02, 0x01][..]));
    assert_eq!(token[3..19], window(TOKEN_EXPIRY));
    assert_eq!(token[19..35], run::<16>(0x10), "account");
    assert_eq!(token[35..51], run::<16>(0x20), "session");
    assert_eq!(token[51..], key().sign(&token[..51]));

    let ticket = hex::<163>(TICKET);
    assert_eq!((ticket[0], &ticket[1..3]), (1, &[0x02, 0x01][..]));
    assert_eq!(ticket[3..19], window(TICKET_EXPIRY));
    assert_eq!(ticket[19..35], run::<16>(0x30), "nonce");
    assert_eq!(ticket[35..51], run::<16>(0x10), "account");
    assert_eq!(ticket[51..67], run::<16>(0x20), "session");
    assert_eq!(ticket[67..99], run::<32>(0x40), "server key");
    assert_eq!(ticket[99..], key().sign(&ticket[..99]));

    let license = hex::<135>(LICENSE);
    assert_eq!((license[0], &license[1..3]), (1, &[0x01, 0x80][..]));
    assert_eq!(license[3..19], run::<16>(0x60), "license");
    assert_eq!(license[19..51], run::<32>(0x40), "server key");
    assert_eq!(license[51..67], window(LICENSE_EXPIRY));
    assert_eq!(license[67..71], 64u32.to_le_bytes(), "max_players");
    assert_eq!(license[71..], key().sign(&license[..71]));
}

/// Damaged input of one format, and the error each damage must give.
fn refuses_damage<T>(valid: &[u8], open: impl Fn(&[u8]) -> Result<T, Error>) {
    let refused = |bytes: &[u8]| open(bytes).err().expect("must be refused");

    let longer = [valid, &[0]].concat();
    for bytes in [&[], &valid[..1], &valid[..valid.len() - 1], &longer] {
        let error = refused(bytes);
        assert_eq!(
            error,
            Error::WrongLength {
                expected: valid.len(),
                actual: bytes.len()
            }
        );
        assert!(error.to_string().contains(&valid.len().to_string()));
    }

    let mut version = valid.to_vec();
    version[0] = 2;
    assert_eq!(
        refused(&version),
        Error::UnsupportedVersion {
            expected: 1,
            actual: 2
        }
    );

    let mut kid = valid.to_vec();
    kid[1..3].copy_from_slice(&[9, 0]);
    assert_eq!(refused(&kid), Error::UnknownKid(RegisteredKid(9)));

    for index in 3..valid.len() {
        let mut flipped = valid.to_vec();
        flipped[index] ^= 0x10;
        assert_eq!(refused(&flipped), Error::InvalidSignature, "byte {index}");
    }
}

#[test]
fn damaged_input_is_refused() {
    refuses_damage(&hex::<SESSION_TOKEN_LEN>(SESSION), |bytes| {
        open_session(bytes, ISSUED_AT)
    });
    refuses_damage(&hex::<JOIN_TICKET_LEN>(TICKET), |bytes| {
        open_ticket(bytes, ISSUED_AT)
    });
    refuses_damage(&hex::<LICENSE_CERTIFICATE_LEN>(LICENSE), |bytes| {
        open_license(bytes, ISSUED_AT)
    });
}

#[test]
fn expiry_is_refused_past_the_allowance_of_each_format() {
    let expired = |expires_at: u64, now: u64| Err(Error::Expired { expires_at, now });

    let token = hex::<115>(SESSION);
    assert!(open_session(&token, TOKEN_EXPIRY + 59).is_ok());
    let late = TOKEN_EXPIRY + 61;
    assert_eq!(
        open_session(&token, late),
        expired(TOKEN_EXPIRY, late).map(|()| session())
    );

    let bytes = hex::<163>(TICKET);
    assert!(open_ticket(&bytes, TICKET_EXPIRY + 9).is_ok());
    let late = TICKET_EXPIRY + 11;
    assert_eq!(
        open_ticket(&bytes, late),
        expired(TICKET_EXPIRY, late).map(|()| ticket())
    );

    let bytes = hex::<135>(LICENSE);
    assert!(open_license(&bytes, LICENSE_EXPIRY + 59).is_ok());
    let late = LICENSE_EXPIRY + 61;
    assert_eq!(
        open_license(&bytes, late),
        expired(LICENSE_EXPIRY, late).map(|()| license())
    );
}

#[test]
fn a_ticket_or_certificate_for_another_server_is_refused() {
    let other = run(0x41);
    assert_eq!(
        TicketClaims::verify(
            &hex::<163>(TICKET),
            &trusting(AUTH_KID),
            &other,
            ISSUED_AT,
            TICKET_SKEW
        ),
        Err(Error::WrongServer)
    );
    assert_eq!(
        LicenseClaims::verify(
            &hex::<135>(LICENSE),
            &trusting(LICENSE_KID),
            &other,
            ISSUED_AT
        ),
        Err(Error::WrongServer)
    );
}

#[test]
fn a_redeemed_ticket_stays_spent_through_the_skew_allowance() {
    let bytes = hex::<163>(TICKET);
    let mut seen = RedemptionCache::new(8);
    let mut redeem = |now| {
        TicketClaims::redeem(
            &bytes,
            &trusting(AUTH_KID),
            &run(0x40),
            now,
            TICKET_SKEW,
            &mut seen,
        )
    };
    assert_eq!(redeem(ISSUED_AT), Ok(ticket()));
    // Still valid 5 s after its expiry, so still remembered.
    for now in [
        ISSUED_AT,
        TICKET_EXPIRY - 1,
        TICKET_EXPIRY,
        TICKET_EXPIRY + 5,
        TICKET_EXPIRY + 9,
    ] {
        assert_eq!(
            redeem(now),
            Err(Error::Replay(ReplayError::Replayed)),
            "{now}"
        );
    }
    assert!(matches!(
        redeem(TICKET_EXPIRY + 10),
        Err(Error::Expired { .. })
    ));
}

#[test]
fn a_refused_ticket_does_not_spend_its_nonce() {
    let bytes = hex::<163>(TICKET);
    let mut seen = RedemptionCache::new(8);
    let mut redeem = |server: u8| {
        TicketClaims::redeem(
            &bytes,
            &trusting(AUTH_KID),
            &run(server),
            ISSUED_AT,
            TICKET_SKEW,
            &mut seen,
        )
    };
    assert_eq!(redeem(0x41), Err(Error::WrongServer));
    assert_eq!(redeem(0x40), Ok(ticket()));
}

#[test]
fn cross_purpose_kids_are_refused() {
    let keys = trusting_both_purposes();

    let token = SessionClaims {
        kid: LICENSE_KID,
        ..session()
    }
    .encode(&key());
    assert_eq!(
        SessionClaims::verify(&token, &keys, ISSUED_AT, TOKEN_SKEW),
        Err(Error::WrongKeyPurpose {
            kid: LICENSE_KID,
            expected: KeyPurpose::Auth,
        })
    );

    let ticket = TicketClaims {
        kid: LICENSE_KID,
        ..ticket()
    }
    .encode(&key());
    assert_eq!(
        TicketClaims::verify(&ticket, &keys, &run(0x40), ISSUED_AT, TICKET_SKEW),
        Err(Error::WrongKeyPurpose {
            kid: LICENSE_KID,
            expected: KeyPurpose::Auth,
        })
    );

    let certificate = LicenseClaims {
        kid: AUTH_KID,
        ..license()
    }
    .encode(&key());
    assert_eq!(
        LicenseClaims::verify(&certificate, &keys, &run(0x40), ISSUED_AT),
        Err(Error::WrongKeyPurpose {
            kid: AUTH_KID,
            expected: KeyPurpose::License,
        })
    );
}

#[test]
fn a_certificate_gives_admission_its_player_cap() {
    assert_eq!(LicenseCertificate::from(license()).max_players, 64);
}
