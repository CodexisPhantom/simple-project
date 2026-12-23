//! Login, refresh and revoke through the router against the throwaway test database.
//!
//! Tests skip when `SIXM_TEST_DATABASE_URL` is unset; set it to run them.

use std::net::SocketAddr;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sixm_central::{AppState, Config, SigningKeyEntry, build_router};
use sqlx_core::query::query;
use sqlx_core::row::Row;
use sqlx_postgres::PgPool;
use tower::ServiceExt;
use zeroize::Zeroizing;

const PASSWORD: &str = "correct horse battery staple";

struct Services {
    app: Router,
    pool: PgPool,
    email: String,
}

struct Reply {
    status: StatusCode,
    body: Vec<u8>,
    took: Duration,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("JSON")
    }

    fn text(&self, field: &str) -> String {
        self.json()[field].as_str().expect("a text").to_owned()
    }
}

impl Services {
    /// Starts the services and registers one account, its email verified.
    async fn new(test: &str, memory_kib: u32) -> Option<Self> {
        let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
            eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping {test}");
            return None;
        };
        let config = Config {
            database_url: database_url.clone(),
            pool_size: 4,
            argon2_memory_kib: memory_kib,
            argon2_iterations: 1,
            signing_keys: vec![SigningKeyEntry {
                kid: 1,
                secret: Zeroizing::new([0x11; 32]),
            }],
            ..Config::default()
        };
        let state = AppState::connect(&config).await.expect("test database");
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let it = Self {
            app: build_router(state),
            pool: PgPool::connect(&database_url).await.expect("pool"),
            email: format!("{test}-{}-{nanos}@example.test", std::process::id()),
        };
        let body = json!({"email": it.email, "password": PASSWORD, "display_name": "Player"});
        let reply = it.post("/v1/accounts", Some(&body), None).await;
        assert_eq!(reply.status, StatusCode::ACCEPTED);
        Some(it)
    }

    async fn verify_email(&self) {
        self.change("email_verified_at = now()").await;
    }

    async fn change(&self, set: &str) {
        query(&format!(
            "UPDATE account.account SET {set} WHERE email = $1::text::citext"
        ))
        .bind(&self.email)
        .execute(&self.pool)
        .await
        .expect("changed");
    }

    async fn post(&self, path: &str, body: Option<&Value>, bearer: Option<&str>) -> Reply {
        let peer: SocketAddr = "203.0.113.77:5000".parse().expect("address");
        let mut request = Request::post(path)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::USER_AGENT, "a".repeat(200))
            .extension(ConnectInfo(peer));
        if let Some(token) = bearer {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let body = body.map_or_else(Body::empty, |body| Body::from(body.to_string()));
        let started = Instant::now();
        let response = self
            .app
            .clone()
            .oneshot(request.body(body).expect("request"))
            .await
            .expect("response");
        let took = started.elapsed();
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        Reply {
            status: response.status(),
            body: to_bytes(response.into_body(), 16 * 1024)
                .await
                .expect("body")
                .to_vec(),
            took,
        }
    }

    async fn login(&self, email: &str, password: &str) -> Reply {
        let body = json!({"email": email, "password": password});
        self.post("/v1/sessions", Some(&body), None).await
    }

    async fn refresh(&self, token: &str) -> Reply {
        let body = json!({"refresh_token": token});
        self.post("/v1/sessions/refresh", Some(&body), None).await
    }
}

#[tokio::test]
async fn login_refresh_reuse_revoke_and_expiry() {
    let Some(it) = Services::new("flow", 64).await else {
        return;
    };
    let early = it.login(&it.email, PASSWORD).await;
    assert_eq!(early.status, StatusCode::FORBIDDEN);
    assert_eq!(early.json(), json!({"error": "email_not_verified"}));
    it.verify_email().await;

    // Login. The address of an account does not depend on its case.
    let first = it.login(&it.email.to_uppercase(), PASSWORD).await;
    assert_eq!(first.status, StatusCode::OK);
    let bytes = |text: String| URL_SAFE_NO_PAD.decode(text).expect("base64url").len();
    assert_eq!(bytes(first.text("access_token")), 115);
    assert_eq!(bytes(first.text("refresh_token")), 32);

    // What the row keeps: the hash of the token, the network, and a user agent that fits.
    let row = query(
        "SELECT host(s.client_ip) AS ip, length(s.user_agent) AS agent, \
             length(s.refresh_hash) AS hash FROM session.session s \
         JOIN account.account a ON a.id = s.account_id WHERE a.email = $1::text::citext",
    )
    .bind(&it.email)
    .fetch_one(&it.pool)
    .await
    .expect("one row");
    assert_eq!(row.get::<String, _>("ip"), "203.0.113.0");
    assert_eq!(
        (row.get::<i32, _>("agent"), row.get::<i32, _>("hash")),
        (128, 32)
    );

    // Refresh gives two new tokens; the old one back ends all of them.
    let second = it.refresh(&first.text("refresh_token")).await;
    assert_eq!(second.status, StatusCode::OK);
    assert_ne!(second.text("refresh_token"), first.text("refresh_token"));
    let reused = it.refresh(&first.text("refresh_token")).await;
    assert_eq!(reused.status, StatusCode::UNAUTHORIZED);
    let ended = it.refresh(&second.text("refresh_token")).await;
    assert_eq!(ended.status, StatusCode::UNAUTHORIZED);

    // Revoke, twice.
    let third = it.login(&it.email, PASSWORD).await;
    let access = third.text("access_token");
    for _ in 0..2 {
        let revoked = it.post("/v1/sessions/revoke", None, Some(&access)).await;
        assert_eq!(revoked.status, StatusCode::NO_CONTENT);
    }
    let ended = it.refresh(&third.text("refresh_token")).await;
    assert_eq!(ended.status, StatusCode::UNAUTHORIZED);

    // Thirty days later.
    let fourth = it.login(&it.email, PASSWORD).await;
    query(
        "UPDATE session.session SET expires_at = now() - interval '1 second' \
         WHERE revoked_at IS NULL AND account_id = \
             (SELECT id FROM account.account WHERE email = $1::text::citext)",
    )
    .bind(&it.email)
    .execute(&it.pool)
    .await
    .expect("aged");
    let expired = it.refresh(&fourth.text("refresh_token")).await;
    assert_eq!(expired.status, StatusCode::UNAUTHORIZED);
    assert_eq!(expired.json(), json!({"error": "invalid_token"}));
}

#[tokio::test]
async fn bad_tokens_and_bodies_are_refused() {
    let Some(it) = Services::new("bad", 64).await else {
        return;
    };
    let unknown = URL_SAFE_NO_PAD.encode([9; 32]);
    for token in ["", "%", "AAAA", &unknown] {
        let reply = it.refresh(token).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{token}");
    }
    let forged = URL_SAFE_NO_PAD.encode([1; 115]);
    for bearer in [None, Some(""), Some("AAAA"), Some(forged.as_str())] {
        let reply = it.post("/v1/sessions/revoke", None, bearer).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    }
    let zero = it.login("a\0b@example.test", PASSWORD).await;
    assert_eq!(zero.status, StatusCode::UNAUTHORIZED);
    let long = it.login(&it.email, &"p".repeat(2000)).await;
    assert_eq!(long.status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn ten_failures_lock_the_account_and_the_lock_ends() {
    let Some(it) = Services::new("lock", 64).await else {
        return;
    };
    it.verify_email().await;
    // Not ten logins in a row: a quarter of an hour has room for five.
    it.change("failed_attempts = 9").await;
    // A good login starts the count again.
    assert_eq!(it.login(&it.email, PASSWORD).await.status, StatusCode::OK);
    let wrong = it.login(&it.email, "wrong password").await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    it.change("failed_attempts = 9").await;
    it.login(&it.email, "wrong password").await;
    // Locked: the right password gets the answer of a wrong one, and nothing is counted.
    let locked = it.login(&it.email, PASSWORD).await;
    assert_eq!(
        (locked.status, &locked.body),
        (StatusCode::UNAUTHORIZED, &wrong.body)
    );
    it.change("locked_until = now() - interval '1 second'")
        .await;
    assert_eq!(it.login(&it.email, PASSWORD).await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_disabled_account_gets_no_tokens() {
    let Some(it) = Services::new("disabled", 64).await else {
        return;
    };
    it.verify_email().await;
    let tokens = it.login(&it.email, PASSWORD).await;
    it.change("disabled_at = now()").await;
    let refresh = it.refresh(&tokens.text("refresh_token")).await;
    assert_eq!(refresh.status, StatusCode::UNAUTHORIZED);
    let login = it.login(&it.email, PASSWORD).await;
    assert_eq!(login.json(), json!({"error": "invalid_credentials"}));
}

#[tokio::test]
async fn unknown_account_and_wrong_password_look_the_same() {
    // A hash that takes long enough to stand out from everything around it.
    let Some(it) = Services::new("same", 16 * 1024).await else {
        return;
    };
    it.verify_email().await;
    let (mut unknown_took, mut wrong_took) = (Vec::new(), Vec::new());
    for _ in 0..5 {
        let unknown = it.login("nobody@example.test", "wrong password").await;
        let wrong = it.login(&it.email, "wrong password").await;
        assert_eq!(unknown.status, StatusCode::UNAUTHORIZED);
        assert_eq!((unknown.status, unknown.body), (wrong.status, wrong.body));
        unknown_took.push(unknown.took);
        wrong_took.push(wrong.took);
    }
    unknown_took.sort();
    wrong_took.sort();
    let (unknown, wrong) = (unknown_took[2], wrong_took[2]);
    println!("unknown account {unknown:?}, wrong password {wrong:?}");
    assert!(
        unknown > wrong / 2 && wrong > unknown / 2,
        "{unknown:?} {wrong:?}"
    );
}
