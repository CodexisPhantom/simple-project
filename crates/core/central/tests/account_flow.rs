//! Registration, verification and password reset through the router against the throwaway test database.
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
use serde_json::{Value, json};
use sixm_central::{AppState, Config, SigningKeyEntry, build_router};
use sqlx_core::row::Row;
use sqlx_postgres::{PgPool, PgPoolOptions};
use tower::ServiceExt;
use zeroize::Zeroizing;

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
        signing_keys: vec![SigningKeyEntry {
            kid: 1,
            secret: Zeroizing::new([0x11; 32]),
        }],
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
    post(app, "/v1/accounts", body).await
}

async fn post(app: &Router, path: &str, body: &serde_json::Value) -> ResponseData {
    let started = Instant::now();
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(path)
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
    let differs =
        |a: Duration, b: Duration| a.abs_diff(b).as_secs_f64() >= 0.1 * (a + b).as_secs_f64();
    // More rounds help on a busy computer, but never hide a real difference: the fastest cannot get
    // below what the work costs.
    for round in 0..30 {
        if round >= 5 && !differs(first_took, second_took) {
            break;
        }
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
        !differs(first_took, second_took),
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

const PASSWORD: &str = "correct horse battery staple";
const NEW_PASSWORD: &str = "a different horse";
const RESETS: &str = "/v1/accounts/password-resets";
/// Little memory: these tests hash often, and none of them measures it.
const FAST_MEMORY_KIB: u32 = 64;

struct Account {
    app: Router,
    pool: PgPool,
    email: String,
}

impl Account {
    /// Registers an address that nobody has.
    async fn new(test: &str) -> Option<Self> {
        let (app, pool, _url) = test_app(FAST_MEMORY_KIB).await?;
        let email = unique_email(test);
        let reply = post_account(&app, &registration_body(&email)).await;
        assert_eq!(reply.status, StatusCode::ACCEPTED);
        Some(Self { app, pool, email })
    }

    /// The payloads of the mails of one kind, the oldest first.
    async fn mails(&self, template: &str) -> Vec<Value> {
        sqlx_core::query::query(
            "SELECT payload FROM account.mail_job \
             WHERE to_address = $1::text::citext AND template = $2 ORDER BY created_at",
        )
        .bind(&self.email)
        .bind(template)
        .fetch_all(&self.pool)
        .await
        .expect("mails")
        .iter()
        .map(|row| row.get("payload"))
        .collect()
    }

    /// Asks for a reset and returns the code of its mail.
    async fn reset_code(&self) -> String {
        let count = self.mails("password_reset").await.len() + 1;
        assert_eq!(self.ask_reset(&self.email).await.0, StatusCode::ACCEPTED);
        code(&self.reset_mails(count).await[count - 1])
    }

    /// Waits until there are `count` mails with a code: one is written after the answer.
    async fn reset_mails(&self, count: usize) -> Vec<Value> {
        for _ in 0..500 {
            let mails = self.mails("password_reset").await;
            if mails.len() >= count {
                assert_eq!(mails.len(), count);
                return mails;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no mail in five seconds");
    }

    async fn ask_reset(&self, email: &str) -> (StatusCode, Vec<u8>) {
        let reply = post(&self.app, RESETS, &json!({ "email": email })).await;
        assert!(reply.no_store);
        (reply.status, reply.body)
    }

    async fn reset(&self, code: &str, password: &str) -> StatusCode {
        let path = format!("{RESETS}/{code}");
        let body = json!({ "password": password });
        post(&self.app, &path, &body).await.status
    }

    async fn verify(&self, code: &str) -> StatusCode {
        let body = json!({ "secret": code });
        post(&self.app, "/v1/accounts/verify", &body).await.status
    }

    async fn login(&self, password: &str) -> (StatusCode, Value) {
        let body = json!({ "email": self.email, "password": password });
        let reply = post(&self.app, "/v1/sessions", &body).await;
        let body = serde_json::from_slice(&reply.body).expect("JSON");
        (reply.status, body)
    }

    /// Makes the codes of the account in `table` older than they may be.
    async fn expire(&self, table: &str) {
        sqlx_core::query::query(&format!(
            "UPDATE account.{table} SET expires_at = now() - interval '1 second' \
             WHERE account_id = (SELECT id FROM account.account WHERE email = $1::text::citext)"
        ))
        .bind(&self.email)
        .execute(&self.pool)
        .await
        .expect("aged");
    }
}

/// The code in a mail, and nothing else is in it.
fn code(payload: &Value) -> String {
    let fields = payload.as_object().expect("an object");
    assert_eq!(fields.len(), 1, "a mail has the code and nothing more");
    fields["secret"].as_str().expect("a code").to_owned()
}

#[tokio::test]
async fn an_address_is_verified_once() {
    let Some(it) = Account::new("verify").await else {
        return;
    };
    let mails = it.mails("verify_email").await;
    assert_eq!(mails.len(), 1);
    let secret = code(&mails[0]);
    assert_eq!(it.login(PASSWORD).await.0, StatusCode::FORBIDDEN);
    for wrong in ["", "no hex", &"0".repeat(64)] {
        assert_eq!(it.verify(wrong).await, StatusCode::BAD_REQUEST);
    }
    assert_eq!(it.verify(&secret).await, StatusCode::NO_CONTENT);
    assert_eq!(it.verify(&secret).await, StatusCode::BAD_REQUEST);
    assert_eq!(it.login(PASSWORD).await.0, StatusCode::OK);
}

#[tokio::test]
async fn an_unverified_login_sends_one_mail_an_hour() {
    let Some(it) = Account::new("again").await else {
        return;
    };
    // The mail of the registration is less than an hour old.
    assert_eq!(it.login(PASSWORD).await.0, StatusCode::FORBIDDEN);
    assert_eq!(it.mails("verify_email").await.len(), 1);

    it.expire("email_verification").await;
    sqlx_core::query::query(
        "UPDATE account.email_verification SET created_at = now() - interval '61 minutes' \
         WHERE account_id = (SELECT id FROM account.account WHERE email = $1::text::citext)",
    )
    .bind(&it.email)
    .execute(&it.pool)
    .await
    .expect("aged");
    // Whoever does not know the password sends nothing.
    assert_eq!(it.login("wrong password").await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(it.mails("verify_email").await.len(), 1);
    let (first, second) = tokio::join!(it.login(PASSWORD), it.login(PASSWORD));
    assert_eq!(first, second);
    assert_eq!(first.0, StatusCode::FORBIDDEN);
    let mails = it.mails("verify_email").await;
    assert_eq!(mails.len(), 2);

    let old = code(&mails[0]);
    assert_eq!(it.verify(&old).await, StatusCode::BAD_REQUEST, "too old");
    let new = code(&mails[1]);
    assert_eq!(it.verify(&new).await, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn a_reset_changes_the_password_and_ends_every_session() {
    let Some(it) = Account::new("reset").await else {
        return;
    };
    let secret = code(&it.mails("verify_email").await[0]);
    assert_eq!(it.verify(&secret).await, StatusCode::NO_CONTENT);
    let mut tokens = Vec::new();
    for _ in 0..2 {
        let (status, body) = it.login(PASSWORD).await;
        assert_eq!(status, StatusCode::OK);
        tokens.push(body["refresh_token"].clone());
    }

    let expired = it.reset_code().await;
    it.expire("password_reset").await;
    let status = it.reset(&expired, NEW_PASSWORD).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "too old");

    let other = it.reset_code().await;
    let secret = it.reset_code().await;
    // A password that is too weak does not use up the code.
    let status = it.reset(&secret, "short").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(it.login(PASSWORD).await.0, StatusCode::OK);
    assert!(it.mails("password_changed").await.is_empty());

    // Two at the same time: the code is good for one of them.
    let (a, b) = tokio::join!(
        it.reset(&secret, NEW_PASSWORD),
        it.reset(&secret, NEW_PASSWORD)
    );
    let mut both = [a, b];
    both.sort();
    assert_eq!(both, [StatusCode::NO_CONTENT, StatusCode::BAD_REQUEST]);
    let status = it.reset(&other, "yet another horse").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "the other code ended too");

    assert_eq!(it.login(PASSWORD).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(it.login(NEW_PASSWORD).await.0, StatusCode::OK);
    for token in tokens {
        let body = json!({ "refresh_token": token });
        let reply = post(&it.app, "/v1/sessions/refresh", &body).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(it.mails("password_changed").await, [json!({})]);
}

#[tokio::test]
async fn a_reset_does_not_tell_whether_there_is_an_account() {
    let Some(it) = Account::new("oracle").await else {
        return;
    };
    let known = it.ask_reset(&it.email).await;
    assert_eq!(known.0, StatusCode::ACCEPTED);
    it.reset_mails(1).await;
    for other in [unique_email("nobody"), "no address".to_owned()] {
        assert_eq!(it.ask_reset(&other).await, known);
    }
    // Three an hour for one account, however it is written; the fourth looks the same.
    it.reset_code().await;
    it.reset_code().await;
    assert_eq!(it.ask_reset(&it.email).await, known);
    assert_eq!(it.ask_reset(&it.email.to_uppercase()).await, known);
    // Long enough for a mail that should not be: the ones before took a few milliseconds.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(it.mails("password_reset").await.len(), 3);
}
