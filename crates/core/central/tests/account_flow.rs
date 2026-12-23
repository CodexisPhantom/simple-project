//! Registration through the router against the throwaway test database.
//!
//! Tests skip when `SIXM_TEST_DATABASE_URL` is unset, like the M8-001
//! database tests; set it to run them.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode};
use sixm_central::{AppState, Config, build_router};
use sqlx_core::row::Row;
use sqlx_postgres::{PgPool, PgPoolOptions};
use tower::ServiceExt;

/// What the services use unless their config says otherwise.
const DEFAULT_MEMORY_KIB: u32 = 64 * 1024;

static EMAIL_COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_email(tag: &str) -> String {
    let counter = EMAIL_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{tag}-{}-{nanos}-{counter}@example.test",
        std::process::id()
    )
}

async fn test_app(argon2_memory_kib: u32) -> Option<(Router, PgPool, String)> {
    let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
        eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping account_flow test");
        return None;
    };
    let config = Config {
        database_url: database_url.clone(),
        pool_size: 4,
        argon2_memory_kib,
        ..Config::default()
    };
    let state = AppState::connect(&config)
        .await
        .expect("connect test database");
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&database_url)
        .await
        .expect("open assertion pool");
    sqlx_core::query::query("SELECT 1")
        .execute(&pool)
        .await
        .expect("warm assertion pool");
    let app = build_router(state);
    let warm = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v1/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("warm app pool");
    assert_eq!(warm.status(), StatusCode::OK);
    Some((app, pool, database_url))
}

struct ResponseData {
    status: StatusCode,
    body: Vec<u8>,
    elapsed: Duration,
    no_store: bool,
}

/// An address that did not register before: one address may do so three times an hour.
fn stranger() -> SocketAddr {
    static LAST: AtomicU32 = AtomicU32::new(0x0a00_0000);
    let ip = LAST.fetch_add(1, Ordering::Relaxed);
    SocketAddr::from((ip.to_be_bytes(), 5000))
}

async fn post_account(app: &Router, body: &serde_json::Value) -> ResponseData {
    let started = Instant::now();
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/accounts")
                .header("content-type", "application/json")
                .extension(ConnectInfo(stranger()))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let no_store = response
        .headers()
        .get(axum::http::header::CACHE_CONTROL)
        .and_then(|value| value.to_str().ok())
        == Some("no-store");
    let body = to_bytes(response.into_body(), 16 * 1024)
        .await
        .unwrap()
        .to_vec();
    ResponseData {
        status,
        body,
        elapsed: started.elapsed(),
        no_store,
    }
}

fn registration_body(email: &str) -> serde_json::Value {
    serde_json::json!({
        "email": email,
        "password": "correct horse battery staple",
        "display_name": "Player One"
    })
}

#[tokio::test]
async fn register_new_and_duplicate_share_response() {
    let Some((app, pool, _url)) = test_app(DEFAULT_MEMORY_KIB).await else {
        return;
    };
    let email = unique_email("new");
    let body = registration_body(&email);

    let first = post_account(&app, &body).await;
    assert_eq!(first.status, StatusCode::ACCEPTED);
    assert!(
        first.no_store,
        "auth response carries Cache-Control: no-store"
    );

    let row = sqlx_core::query::query(
        "SELECT password_hash, (email_verified_at IS NULL) AS unverified \
         FROM account.account WHERE email = $1",
    )
    .bind(&email)
    .fetch_one(&pool)
    .await
    .unwrap();
    let password_hash: String = row.try_get("password_hash").unwrap();
    let unverified: bool = row.try_get("unverified").unwrap();
    assert!(unverified, "registration starts unverified");
    assert!(
        password_hash.starts_with("$argon2id$v=19$"),
        "{password_hash}"
    );
    assert!(password_hash.contains("m=65536,t=3,p=1"), "{password_hash}");

    let first_text = String::from_utf8_lossy(&first.body);
    assert!(!first_text.contains("correct horse battery staple"));
    assert!(!first_text.contains(&password_hash));
    assert!(!first_text.contains("$argon2id$"));

    let verification_count: i64 = sqlx_core::query::query(
        "SELECT count(*) AS count FROM account.email_verification ev \
         JOIN account.account a ON a.id = ev.account_id WHERE a.email = $1",
    )
    .bind(&email)
    .fetch_one(&pool)
    .await
    .unwrap()
    .try_get("count")
    .unwrap();
    assert_eq!(verification_count, 1);

    let verify_jobs: i64 = sqlx_core::query::query(
        "SELECT count(*) AS count FROM account.mail_job \
         WHERE to_address = $1 AND template = 'verify_email'",
    )
    .bind(&email)
    .fetch_one(&pool)
    .await
    .unwrap()
    .try_get("count")
    .unwrap();
    assert_eq!(verify_jobs, 1);

    let second = post_account(&app, &body).await;
    assert_eq!(second.status, StatusCode::ACCEPTED);
    assert!(
        second.no_store,
        "auth response carries Cache-Control: no-store"
    );
    assert_eq!(second.body, first.body, "duplicate body is byte-identical");
    let second_text = String::from_utf8_lossy(&second.body);
    assert!(!second_text.contains("correct horse battery staple"));
    assert!(!second_text.contains(&password_hash));

    let accounts: i64 =
        sqlx_core::query::query("SELECT count(*) AS count FROM account.account WHERE email = $1")
            .bind(&email)
            .fetch_one(&pool)
            .await
            .unwrap()
            .try_get("count")
            .unwrap();
    assert_eq!(accounts, 1, "duplicate does not insert a second account");

    let already_rows = sqlx_core::query::query(
        "SELECT to_address::text AS to_address FROM account.mail_job \
         WHERE template = 'already_registered' AND to_address = $1",
    )
    .bind(&email)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(already_rows.len(), 1, "duplicate enqueues one notice");
    let to_address: String = already_rows[0].try_get("to_address").unwrap();
    assert_eq!(to_address, email);
}

#[tokio::test]
async fn duplicate_registration_timing_is_within_noise() {
    // A quarter of the usual memory: long enough to stand out, and quick in a debug build.
    let Some((app, _pool, _url)) = test_app(DEFAULT_MEMORY_KIB / 4).await else {
        return;
    };
    // The fastest of a few: whatever else the computer does only makes one slower.
    let (mut first_took, mut second_took) = (Duration::MAX, Duration::MAX);
    for _ in 0..5 {
        let body = registration_body(&unique_email("timing"));
        let first = post_account(&app, &body).await;
        assert_eq!(first.status, StatusCode::ACCEPTED);
        let second = post_account(&app, &body).await;
        assert_eq!(second.status, StatusCode::ACCEPTED);
        assert_eq!(first.body, second.body);
        first_took = first_took.min(first.elapsed);
        second_took = second_took.min(second.elapsed);
    }

    let first_ms = first_took.as_secs_f64() * 1000.0;
    let second_ms = second_took.as_secs_f64() * 1000.0;
    let mean_ms = (first_ms + second_ms) / 2.0;
    let difference_ms = (first_ms - second_ms).abs();
    eprintln!(
        "registration timing: success {first_ms:.2} ms, duplicate {second_ms:.2} ms, \
         mean {mean_ms:.2} ms, difference {difference_ms:.2} ms"
    );
    assert!(
        difference_ms < 0.2 * mean_ms,
        "duplicate timing differs too much: success {first_ms:.2} ms, duplicate \
         {second_ms:.2} ms, mean {mean_ms:.2} ms"
    );
}

#[tokio::test]
async fn weak_password_and_malformed_email_return_422_with_fields() {
    let Some((app, pool, _url)) = test_app(DEFAULT_MEMORY_KIB).await else {
        return;
    };

    let weak_email = unique_email("weak");
    let weak = post_account(
        &app,
        &serde_json::json!({
            "email": weak_email,
            "password": "short",
            "display_name": "Player One"
        }),
    )
    .await;
    assert_eq!(weak.status, StatusCode::UNPROCESSABLE_ENTITY);
    let weak_body: serde_json::Value = serde_json::from_slice(&weak.body).unwrap();
    let weak_fields = weak_body["fields"].as_array().expect("field list");
    assert!(
        weak_fields.iter().any(|field| field == "password"),
        "{weak_body}"
    );
    assert!(
        !weak_fields.iter().any(|field| field == "email"),
        "{weak_body}"
    );
    assert!(!String::from_utf8_lossy(&weak.body).contains("short"));

    let malformed = post_account(
        &app,
        &serde_json::json!({
            "email": "not-an-email",
            "password": "correct horse battery staple",
            "display_name": "Player One"
        }),
    )
    .await;
    assert_eq!(malformed.status, StatusCode::UNPROCESSABLE_ENTITY);
    let malformed_body: serde_json::Value = serde_json::from_slice(&malformed.body).unwrap();
    let malformed_fields = malformed_body["fields"].as_array().expect("field list");
    assert!(
        malformed_fields.iter().any(|field| field == "email"),
        "{malformed_body}"
    );
    assert!(
        !malformed_fields.iter().any(|field| field == "password"),
        "{malformed_body}"
    );
    assert!(!String::from_utf8_lossy(&malformed.body).contains("correct horse battery staple"));

    let accounts: i64 =
        sqlx_core::query::query("SELECT count(*) AS count FROM account.account WHERE email = $1")
            .bind(&weak_email)
            .fetch_one(&pool)
            .await
            .unwrap()
            .try_get("count")
            .unwrap();
    assert_eq!(accounts, 0, "invalid registration stores nothing");
}
