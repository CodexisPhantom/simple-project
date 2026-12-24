//! These run against the database of `SIXM_TEST_DATABASE_URL`, and skip without it.

use sixm_security::{
    Error as SecurityError, MAX_CLOCK_SKEW_SECS, PublicKeySet, RegisteredKid, SigningKey,
    auth_retired_at,
};
use zeroize::Zeroizing;

use super::*;
use crate::config::{Config, SigningKeyEntry};

const PASSWORD: &str = "correct horse battery staple";
const NOBODY: Caller = Caller {
    ip: None,
    user_agent: None,
};

/// The public half of `key(1, 0x11)`.
fn trusted() -> PublicKeySet {
    let mut keys = PublicKeySet::new();
    let key = SigningKey::from_seed(&[0x11; 32]).public_key();
    keys.insert(RegisteredKid(1), key).expect("a new kid");
    keys
}

fn key(kid: u16, seed: u8) -> SigningKeyEntry {
    SigningKeyEntry {
        kid,
        secret: Zeroizing::new([seed; 32]),
    }
}

/// The services with a hash that is cheap, and one account of its own for the test.
async fn setup(test: &str, signing_keys: Vec<SigningKeyEntry>) -> Option<(AppState, String)> {
    let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
        eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping {test}");
        return None;
    };
    let config = Config {
        database_url,
        pool_size: 4,
        argon2_memory_kib: 64,
        argon2_iterations: 1,
        signing_keys,
        ..Config::default()
    };
    let state = AppState::connect(&config).await.expect("test database");
    let unique = u64::from_le_bytes(std::array::from_fn(|_| rand_byte()));
    let email = format!("{test}-{unique:x}@example.test").replace('_', "-");
    let hash = account::hash_password(PASSWORD, &state.password_params).expect("hash");
    query(
        "INSERT INTO account.account (email, password_hash, display_name, email_verified_at) \
         VALUES ($1::text::citext, $2, 'Session Test', now())",
    )
    .bind(&email)
    .bind(hash)
    .execute(&state.pool)
    .await
    .expect("account");
    Some((state, email))
}

fn rand_byte() -> u8 {
    let mut byte = [0];
    OsRng.fill_bytes(&mut byte);
    byte[0]
}

async fn tokens(state: &AppState, email: &str) -> TokensResponse {
    let password = Zeroizing::new(PASSWORD.to_owned());
    match log_in(state, email, password, &NOBODY).await {
        Ok(tokens) => tokens,
        Err(refusal) => panic!("refused with {}", refusal.into_response().status()),
    }
}

fn claims(tokens: &TokensResponse, keys: &PublicKeySet) -> sixm_security::Result<SessionClaims> {
    let token = URL_SAFE_NO_PAD.decode(&tokens.access_token).expect("text");
    let issued_at = tokens.access_expires_at - AUTH_ARTIFACT_LIFETIME_SECS;
    SessionClaims::verify(&token, keys, issued_at, MAX_CLOCK_SKEW_SECS)
}

fn is_refused(answer: &Answer<TokensResponse>) -> bool {
    matches!(answer, Err(Refusal::Token))
}

#[tokio::test]
async fn concurrent_refresh_has_one_winner() {
    let Some((state, email)) = setup("concurrent", vec![key(1, 0x11)]).await else {
        return;
    };
    for _ in 0..20 {
        let first = tokens(&state, &email).await;
        let (a, b) = tokio::join!(
            rotate(&state, &first.refresh_token, &NOBODY),
            rotate(&state, &first.refresh_token, &NOBODY)
        );
        let answers = [a, b];
        assert_eq!(answers.iter().filter(|answer| answer.is_ok()).count(), 1);
        assert_eq!(
            answers.iter().filter(|answer| is_refused(answer)).count(),
            1
        );
    }
}

#[tokio::test]
async fn reuse_revokes_chain() {
    let Some((state, email)) = setup("reuse", vec![key(1, 0x11)]).await else {
        return;
    };
    let other = tokens(&state, &email).await;
    let first = tokens(&state, &email).await;
    let Ok(second) = rotate(&state, &first.refresh_token, &NOBODY).await else {
        panic!("the first refresh is good");
    };
    let keys = &trusted();
    let chain = |tokens| claims(tokens, keys).expect("valid").session;
    assert_eq!(chain(&first), chain(&second));
    assert_ne!(chain(&first), chain(&other));

    assert!(is_refused(
        &rotate(&state, &first.refresh_token, &NOBODY).await
    ));
    assert!(is_refused(
        &rotate(&state, &second.refresh_token, &NOBODY).await
    ));
    // Another login of the same account goes on.
    assert!(rotate(&state, &other.refresh_token, &NOBODY).await.is_ok());
}

/// A thief and the owner at the same time: whatever comes first, no token of the chain is left.
#[tokio::test]
async fn reuse_next_to_a_refresh_leaves_no_live_session() {
    let Some((state, email)) = setup("race", vec![key(1, 0x11)]).await else {
        return;
    };
    for _ in 0..20 {
        let first = tokens(&state, &email).await;
        let Ok(second) = rotate(&state, &first.refresh_token, &NOBODY).await else {
            panic!("the first refresh is good");
        };
        let (reuse, _) = tokio::join!(
            rotate(&state, &first.refresh_token, &NOBODY),
            rotate(&state, &second.refresh_token, &NOBODY)
        );
        assert!(is_refused(&reuse));
        let session = claims(&second, &trusted()).expect("valid").session;
        let live = query(
            "SELECT count(*) AS live FROM session.session \
             WHERE chain_id = $1::text::uuid AND revoked_at IS NULL",
        )
        .bind(format!("{session:032x}"))
        .fetch_one(&state.pool)
        .await
        .expect("count");
        assert_eq!(live.try_get::<i64, _>("live").expect("number"), 0);
    }
}

#[tokio::test]
async fn revoked_session_mints_nothing() {
    let Some((state, email)) = setup("revoked", vec![key(1, 0x11)]).await else {
        return;
    };
    let tokens = tokens(&state, &email).await;
    let mut headers = HeaderMap::new();
    let value = format!("Bearer {}", tokens.access_token);
    headers.insert(header::AUTHORIZATION, value.parse().expect("header"));
    for _ in 0..2 {
        assert!(end_session(&state, &headers).await.is_ok());
    }
    assert!(is_refused(
        &rotate(&state, &tokens.refresh_token, &NOBODY).await
    ));
}

#[tokio::test]
async fn access_token_verifies_offline() {
    let Some((state, email)) = setup("offline", vec![key(1, 0x11)]).await else {
        return;
    };
    let tokens = tokens(&state, &email).await;
    let claims = claims(&tokens, &trusted()).expect("the key verifies it");
    let row = query("SELECT id::text FROM account.account WHERE email = $1::text::citext")
        .bind(&email)
        .fetch_one(&state.pool)
        .await
        .expect("account");
    let id: String = row.try_get("id").expect("id");
    assert_eq!(format!("{:032x}", claims.account), id.replace('-', ""));
    assert_eq!(claims.kid, RegisteredKid(1));
}

#[tokio::test]
async fn retired_kid_stops_verifying() {
    let Some((old, email)) = setup("retired", vec![key(1, 1)]).await else {
        return;
    };
    let token = tokens(&old, &email).await;
    let two = crate::signing::SigningKeys::from_entries(&[key(1, 1), key(2, 2)]).expect("keys");
    let mut rotated = old.clone();
    rotated.keys = two;
    let mut keys = rotated.keys.key_list().key_set().expect("keys");
    // New tokens use the new key while the old ones still verify.
    let new = tokens(&rotated, &email).await;
    assert_eq!(claims(&new, &keys).expect("valid").kid, RegisteredKid(2));
    assert_eq!(claims(&token, &keys).expect("valid").kid, RegisteredKid(1));

    let issued_at = token.access_expires_at - AUTH_ARTIFACT_LIFETIME_SECS;
    assert!(auth_retired_at(issued_at) > token.access_expires_at);
    keys.remove(RegisteredKid(1));
    assert_eq!(
        claims(&token, &keys),
        Err(SecurityError::UnknownKid(RegisteredKid(1)))
    );
    assert!(claims(&new, &keys).is_ok());
}

#[test]
fn an_address_is_cut_to_its_network() {
    for (from, to) in [
        ("203.0.113.77", "203.0.113.0"),
        ("::ffff:203.0.113.77", "203.0.113.0"),
        ("2001:db8:1:2:3:4:5:6", "2001:db8:1:2::"),
    ] {
        let ip: IpAddr = from.parse().expect("address");
        assert_eq!(truncated(ip).to_string(), to);
    }
}
