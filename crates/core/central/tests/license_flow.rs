//! Issue, certificate, rotation and revocation of a license through the router against the
//! throwaway test database.
//!
//! Tests skip when `SIXM_TEST_DATABASE_URL` is unset; set it to run them.

use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sixm_central::{AppState, Config, SigningKeyEntry, build_router};
use sixm_security::{LicenseClaims, PublicKeySet, SigningKey};
use sqlx_core::query::query;
use sqlx_postgres::PgPool;
use tower::ServiceExt;
use zeroize::Zeroizing;

const ADMIN: &str = "an-admin-token-of-more-than-32-characters";
const CERTIFICATES: &str = "/v1/licenses/certificates";

struct Services {
    app: Router,
    pool: PgPool,
}

impl Services {
    async fn new(test: &str) -> Option<Self> {
        let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
            eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping {test}");
            return None;
        };
        let config = Config {
            database_url: database_url.clone(),
            pool_size: 2,
            signing_keys: vec![SigningKeyEntry {
                kid: 32_768,
                secret: Zeroizing::new([0x22; 32]),
            }],
            ..Config::default()
        };
        let state = AppState::connect(&config).await.expect("test database");
        Some(Self {
            app: build_router(state.with_admin_token(ADMIN).expect("long enough")),
            pool: PgPool::connect(&database_url).await.expect("pool"),
        })
    }

    async fn post(&self, path: &str, bearer: Option<&str>, body: &Value) -> (StatusCode, Value) {
        let mut request = Request::post(path).header(header::CONTENT_TYPE, "application/json");
        if let Some(token) = bearer {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let request = request.body(Body::from(body.to_string())).expect("request");
        let response = self.app.clone().oneshot(request).await.expect("response");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let status = response.status();
        let body = to_bytes(response.into_body(), 16 * 1024)
            .await
            .expect("body");
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    /// The id and the key of a new license.
    async fn issue(&self) -> (String, String) {
        let body = json!({"operator_email": "operator@example.test", "max_players": 64});
        let (status, license) = self.post("/v1/licenses", Some(ADMIN), &body).await;
        assert_eq!(status, StatusCode::CREATED);
        let text = |field: &str| license[field].as_str().expect("a text").to_owned();
        (text("license_id"), text("license_key"))
    }

    async fn certificate(&self, key: &str, server_key: &[u8; 32]) -> (StatusCode, Value) {
        let body = json!({"server_key": URL_SAFE_NO_PAD.encode(server_key)});
        self.post(CERTIFICATES, Some(key), &body).await
    }
}

/// A public key of its own for each run and `name`.
fn server_key(name: &str) -> [u8; 32] {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seed = Sha256::digest(format!("{name} {nanos} {}", std::process::id()));
    *SigningKey::from_seed(&seed.into()).public_key().as_bytes()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn verify(answer: &Value, server_key: &[u8; 32]) -> LicenseClaims {
    let text = answer["certificate"].as_str().expect("a certificate");
    let bytes = URL_SAFE_NO_PAD.decode(text).expect("base64url");
    LicenseClaims::verify(&bytes, PublicKeySet::embedded(), server_key, now()).expect("valid")
}

#[tokio::test]
async fn issue_certificate_rotate_and_revoke() {
    let Some(it) = Services::new("issue_certificate_rotate_and_revoke").await else {
        return;
    };
    let (id, key) = it.issue().await;
    let (old, new) = (server_key("old"), server_key("new"));

    let (status, first) = it.certificate(&key, &old).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(verify(&first, &old).max_players, 64);
    assert_eq!(first["previous_until"], Value::Null);
    // The same key again is not a rotation.
    let (_, again) = it.certificate(&key, &old).await;
    assert_eq!(again["previous_until"], Value::Null);

    // A new key: both certificates verify, and the old key has seven days.
    let (status, second) = it.certificate(&key, &new).await;
    assert_eq!(status, StatusCode::OK);
    verify(&first, &old);
    verify(&second, &new);
    let until = second["previous_until"].as_u64().expect("a date");
    let week = 7 * 24 * 60 * 60;
    assert!(
        (now() + week - 60..=now() + week).contains(&until),
        "{until}"
    );
    // Asking again does not make the window longer.
    let (_, again) = it.certificate(&key, &new).await;
    assert_eq!(again["previous_until"], second["previous_until"]);

    let revoke = format!("/v1/licenses/{id}/revoke");
    let reason = json!({"reason": "test"});
    for _ in 0..2 {
        let (status, _) = it.post(&revoke, Some(ADMIN), &reason).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    let revoked = it.certificate(&key, &new).await;
    assert_eq!(
        revoked,
        (StatusCode::FORBIDDEN, json!({"error": "license_inactive"}))
    );

    // An expired license gets the same answer.
    let (id, key) = it.issue().await;
    query("UPDATE license.license SET expires_at = now() - interval '1 second' WHERE id = $1::text::uuid")
        .bind(&id)
        .execute(&it.pool)
        .await
        .expect("aged");
    assert_eq!(it.certificate(&key, &server_key("late")).await, revoked);
}

#[tokio::test]
async fn admin_routes_need_the_admin_token() {
    let Some(it) = Services::new("admin_routes_need_the_admin_token").await else {
        return;
    };
    let (id, key) = it.issue().await;
    for path in ["/v1/licenses", &format!("/v1/licenses/{id}/revoke")] {
        for (token, status) in [
            (None, StatusCode::UNAUTHORIZED),
            (Some("wrong"), StatusCode::FORBIDDEN),
            // The key of a license is no admin token.
            (Some(key.as_str()), StatusCode::FORBIDDEN),
        ] {
            assert_eq!(it.post(path, token, &json!({})).await.0, status, "{path}");
        }
    }
    let (status, _) = it.certificate(&key, &server_key("still active")).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn bad_requests_are_refused() {
    let Some(it) = Services::new("bad_requests_are_refused").await else {
        return;
    };
    for body in [
        json!({"operator_email": "nobody"}),
        json!({"operator_email": "a@example.test", "max_players": -1}),
        json!({}),
    ] {
        let (status, _) = it.post("/v1/licenses", Some(ADMIN), &body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }
    let reason = json!({"reason": "test"});
    for id in ["nothing", "00000000-0000-0000-0000-000000000000"] {
        let path = format!("/v1/licenses/{id}/revoke");
        let (status, _) = it.post(&path, Some(ADMIN), &reason).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    let (_, key) = it.issue().await;
    // 32 bytes that are not a point of the curve.
    let mut no_point = [0; 32];
    no_point[0] = 2;
    let (status, _) = it.certificate(&key, &no_point).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let mine = server_key("mine");
    for wrong in ["", "AAAA", &URL_SAFE_NO_PAD.encode([1; 32])] {
        let (status, _) = it.certificate(wrong, &mine).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    // One public key belongs to one license.
    assert_eq!(it.certificate(&key, &mine).await.0, StatusCode::OK);
    let (_, other) = it.issue().await;
    let (status, _) = it.certificate(&other, &mine).await;
    assert_eq!(status, StatusCode::CONFLICT);
}
