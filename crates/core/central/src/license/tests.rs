//! These run against the database of `SIXM_TEST_DATABASE_URL`, and skip without it.

use std::io::Write;
use std::sync::{Arc, Mutex};

use axum::body::{Body as HttpBody, to_bytes};
use axum::http::header;
use sixm_security::{AdmissionPolicy, PublicKeySet, SigningKey};
use tower::ServiceExt;

use super::*;
use crate::app::build_router;
use crate::config::{Config, SigningKeyEntry};

const ADMIN: &str = "an-admin-token-of-more-than-32-characters";

async fn setup(test: &str) -> Option<AppState> {
    let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
        eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping {test}");
        return None;
    };
    let config = Config {
        database_url,
        pool_size: 2,
        // The license key of `PublicKeySet::embedded`.
        signing_keys: vec![SigningKeyEntry {
            kid: 32_768,
            secret: Zeroizing::new([0x22; 32]),
        }],
        ..Config::default()
    };
    let state = AppState::connect(&config).await.expect("test database");
    Some(state.with_admin_token(ADMIN).expect("long enough"))
}

/// A public key no other run has: one belongs to a single license.
fn server_key() -> [u8; PUBLIC_KEY_LEN] {
    let mut seed = [0; 32];
    OsRng.fill_bytes(&mut seed);
    *SigningKey::from_seed(&seed).public_key().as_bytes()
}

async fn license(state: &AppState, max_players: i32) -> IssueResponse {
    let request = IssueRequest {
        operator_email: "operator@example.test".to_owned(),
        max_players,
    };
    match add_license(state, &request).await {
        Ok(license) => license,
        Err(refusal) => panic!("refused with {}", refusal.into_response().status()),
    }
}

/// The certificate of a new license, and what it says.
async fn certified(state: &AppState, max_players: i32) -> (Vec<u8>, LicenseClaims) {
    let license = license(state, max_players).await;
    let key = URL_SAFE_NO_PAD.decode(license.license_key).expect("text");
    let server = server_key();
    let Ok(answer) = sign_certificate(state, &key, server).await else {
        panic!("a new license gets a certificate");
    };
    let bytes = URL_SAFE_NO_PAD.decode(answer.certificate).expect("text");
    let now = unix_secs(state.clock.unix_ms());
    let claims = LicenseClaims::verify(&bytes, PublicKeySet::embedded(), &server, now)
        .expect("the embedded key verifies it");
    assert_eq!(
        claims.license,
        uuid_number(&license.license_id).expect("id")
    );
    (bytes, claims)
}

#[tokio::test]
async fn certificate_layout_is_135_bytes() {
    let Some(state) = setup("certificate_layout").await else {
        return;
    };
    let (bytes, claims) = certified(&state, 64).await;
    assert_eq!(bytes.len(), 135);
    assert_eq!(bytes[1..3], 32_768u16.to_le_bytes());
    assert_eq!(bytes[3..19], claims.license.to_le_bytes());
    assert_eq!(bytes[19..51], claims.server_key);
    assert_eq!(bytes[51..59], claims.validity.issued_at.to_le_bytes());
    assert_eq!(bytes[59..67], claims.validity.expires_at.to_le_bytes());
    assert_eq!(bytes[67..71], 64u32.to_le_bytes());
}

#[tokio::test]
async fn max_players_zero_is_uncapped() {
    let Some(state) = setup("max_players_zero").await else {
        return;
    };
    let (_, claims) = certified(&state, 0).await;
    assert_eq!(claims.max_players, 0);
    assert_eq!(AdmissionPolicy::licensed(claims.into()).capacity(), None);
}

#[tokio::test]
async fn validity_is_one_year() {
    let Some(state) = setup("validity").await else {
        return;
    };
    let before = unix_secs(state.clock.unix_ms());
    let license = license(&state, 0).await;
    let after = unix_secs(state.clock.unix_ms());
    let year = 365 * 24 * 60 * 60;
    assert!((before + year..=after + year).contains(&license.expires_at));

    // A certificate never outlives its license.
    let (_, claims) = certified(&state, 0).await;
    let validity = claims.validity;
    assert!(validity.expires_at - validity.issued_at <= year);
    assert!(validity.expires_at - validity.issued_at >= year - 60);
}

#[tokio::test]
async fn license_key_is_shown_once() {
    let Some(state) = setup("license_key").await else {
        return;
    };
    let license = license(&state, 0).await;
    let key = URL_SAFE_NO_PAD.decode(&license.license_key).expect("text");
    let Ok(answer) = sign_certificate(&state, &key, server_key()).await else {
        panic!("a new license gets a certificate");
    };
    let later = serde_json::to_string(&answer).expect("JSON");
    assert!(!later.contains(&license.license_key));

    let row =
        query("SELECT key_hash, l::text AS shown FROM license.license l WHERE id = $1::text::uuid")
            .bind(&license.license_id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    let hash: Vec<u8> = row.try_get("key_hash").expect("hash");
    assert_eq!(hash, Sha256::digest(&key).to_vec());
    let shown: String = row.try_get("shown").expect("text");
    let hex: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
    assert!(!shown.contains(&hex) && !shown.contains(&license.license_key));
}

/// Keeps what is logged.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log").write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn admin_token_never_logged() {
    let Some(state) = setup("admin_token").await else {
        return;
    };
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let app = build_router(state);
    let wrong = ADMIN.replace("admin", "other");
    for (token, status) in [
        (ADMIN, StatusCode::CREATED),
        (wrong.as_str(), StatusCode::FORBIDDEN),
    ] {
        let request = Request::post("/v1/licenses")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(HttpBody::from(
                r#"{"operator_email":"operator@example.test"}"#,
            ))
            .expect("request");
        let response = app.clone().oneshot(request).await.expect("response");
        assert_eq!(response.status(), status);
        let body = to_bytes(response.into_body(), 1024).await.expect("body");
        assert!(!String::from_utf8_lossy(&body).contains(token));
    }
    let log = String::from_utf8(log.0.lock().expect("log").clone()).expect("text");
    assert!(
        log.contains("license_issued") && log.contains("admin_refused"),
        "{log}"
    );
    assert!(!log.contains(ADMIN) && !log.contains(&wrong), "{log}");
}

#[tokio::test]
async fn a_short_admin_token_is_refused() {
    let pool = sqlx_postgres::PgPoolOptions::new()
        .connect_lazy("postgres://sixm:sixm@127.0.0.1:1/sixm_services")
        .expect("pool");
    let clock = Arc::new(sixm_telemetry::clock::SystemClock);
    let state = AppState::new(pool, crate::signing::SigningKeys::empty(), clock);
    assert!(state.clone().with_admin_token(&ADMIN[..31]).is_err());
    assert!(state.with_admin_token(&ADMIN[..32]).is_ok());
}
