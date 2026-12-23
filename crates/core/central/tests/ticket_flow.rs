//! Who gets a join ticket, through the router against the throwaway test database.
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
use sixm_security::{MAX_CLOCK_SKEW_SECS, PublicKeySet, SigningKey, TicketClaims};
use sqlx_core::query::query;
use sqlx_postgres::PgPool;
use tower::ServiceExt;
use zeroize::Zeroizing;

const ADMIN: &str = "an-admin-token-of-more-than-32-characters";
const PASSWORD: &str = "correct horse battery staple";

struct Services {
    app: Router,
    pool: PgPool,
    /// Makes the names and keys of this run its own.
    run: String,
}

/// A licensed server.
struct Server {
    license: String,
    license_key: String,
    key: [u8; 32],
}

impl Services {
    async fn new(test: &str) -> Option<Self> {
        let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
            eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping {test}");
            return None;
        };
        let key = |kid, seed| SigningKeyEntry {
            kid,
            secret: Zeroizing::new([seed; 32]),
        };
        let config = Config {
            database_url: database_url.clone(),
            pool_size: 2,
            argon2_memory_kib: 64,
            argon2_iterations: 1,
            signing_keys: vec![key(1, 0x11), key(32_768, 0x22)],
            ..Config::default()
        };
        let state = AppState::connect(&config).await.expect("test database");
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Some(Self {
            app: build_router(state.with_admin_token(ADMIN).expect("long enough")),
            pool: PgPool::connect(&database_url).await.expect("pool"),
            run: format!("{test}-{}-{nanos}", std::process::id()),
        })
    }

    async fn post(&self, path: &str, bearer: &str, body: &Value) -> (StatusCode, Value) {
        let request = Request::post(path)
            .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .expect("request");
        let response = self.app.clone().oneshot(request).await.expect("response");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let status = response.status();
        let body = to_bytes(response.into_body(), 16 * 1024)
            .await
            .expect("body");
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    /// Runs `sql`, which has one parameter, a text.
    async fn change(&self, sql: &str, parameter: &str) {
        let done = query(sql).bind(parameter).execute(&self.pool).await;
        assert_eq!(done.expect("changed").rows_affected(), 1, "{sql}");
    }

    /// The email address and an access token of a new player with a verified address.
    async fn player(&self) -> (String, String) {
        let email = format!("{}@example.test", self.run);
        let body = json!({"email": email, "password": PASSWORD, "display_name": "Player"});
        let (status, _) = self.post("/v1/accounts", "", &body).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        self.change(
            "UPDATE account.account SET email_verified_at = now() WHERE email = $1::text::citext",
            &email,
        )
        .await;
        let (_, tokens) = self.post("/v1/sessions", "", &body).await;
        let token = tokens["access_token"].as_str().expect("a token").to_owned();
        (email, token)
    }

    async fn server(&self, name: &str, max_players: i32) -> Server {
        let body = json!({"operator_email": "operator@example.test", "max_players": max_players});
        let (_, license) = self.post("/v1/licenses", ADMIN, &body).await;
        let text = |field: &str| license[field].as_str().expect("a text").to_owned();
        let server = Server {
            license: text("license_id"),
            license_key: text("license_key"),
            key: self.key(name),
        };
        self.certify(&server.license_key, &server.key).await;
        server
    }

    /// Moves the license to the server with `key`.
    async fn certify(&self, license_key: &str, key: &[u8; 32]) {
        let body = json!({"server_key": URL_SAFE_NO_PAD.encode(key)});
        let (status, _) = self
            .post("/v1/licenses/certificates", license_key, &body)
            .await;
        assert_eq!(status, StatusCode::OK);
    }

    fn key(&self, name: &str) -> [u8; 32] {
        let seed = Sha256::digest(format!("{} {name}", self.run));
        *SigningKey::from_seed(&seed.into()).public_key().as_bytes()
    }

    async fn ticket(&self, token: &str, key: &[u8; 32]) -> (StatusCode, Value) {
        let body = json!({"server_key": URL_SAFE_NO_PAD.encode(key)});
        self.post("/v1/join-tickets", token, &body).await
    }

    /// Asserts that the player gets a ticket that the server with `key` accepts.
    async fn assert_admitted(&self, token: &str, key: &[u8; 32]) {
        let (status, answer) = self.ticket(token, key).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let ticket = answer["ticket"].as_str().expect("a ticket");
        let ticket = URL_SAFE_NO_PAD.decode(ticket).expect("base64url");
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let keys = PublicKeySet::embedded();
        TicketClaims::verify(&ticket, keys, key, now, MAX_CLOCK_SKEW_SECS).expect("valid");
    }
}

fn refused(status: StatusCode, error: &str) -> (StatusCode, Value) {
    (status, json!({"error": error}))
}

#[tokio::test]
async fn the_license_decides() {
    let Some(it) = Services::new("license").await else {
        return;
    };
    let (_, token) = it.player().await;
    let forbidden = |error| refused(StatusCode::FORBIDDEN, error);
    let unlicensed = it.key("unlicensed");
    assert_eq!(
        it.ticket(&token, &unlicensed).await,
        forbidden("server_not_licensed")
    );

    let server = it.server("revoked", 0).await;
    it.assert_admitted(&token, &server.key).await;
    let path = format!("/v1/licenses/{}/revoke", server.license);
    it.post(&path, ADMIN, &json!({"reason": "test"})).await;
    assert_eq!(
        it.ticket(&token, &server.key).await,
        forbidden("license_revoked")
    );

    let server = it.server("expired", 0).await;
    it.change(
        "UPDATE license.license SET expires_at = now() - interval '1 second' WHERE id = $1::text::uuid",
        &server.license,
    )
    .await;
    assert_eq!(
        it.ticket(&token, &server.key).await,
        forbidden("license_expired")
    );
}

#[tokio::test]
async fn a_full_server_gets_no_more_players() {
    let Some(it) = Services::new("full").await else {
        return;
    };
    let (_, token) = it.player().await;
    for (cap, is_full) in [(64, true), (0, false)] {
        let server = it.server(&format!("cap {cap}"), cap).await;
        // One that is not on the list has no count.
        it.assert_admitted(&token, &server.key).await;
        it.change(
            "INSERT INTO listing.server (id, public_key, name, address, region, players_online, \
                 protocol_version, info_digest) \
             SELECT id, server_key, 'Full', '203.0.113.7:30120', 'eu', 64, 1, '' \
             FROM license.license WHERE id = $1::text::uuid",
            &server.license,
        )
        .await;
        if !is_full {
            it.assert_admitted(&token, &server.key).await;
            continue;
        }
        let full = json!({"error": "server_full", "max_players": 64});
        assert_eq!(
            it.ticket(&token, &server.key).await,
            (StatusCode::CONFLICT, full)
        );
        it.change(
            "UPDATE listing.server SET players_online = 63 WHERE id = $1::text::uuid",
            &server.license,
        )
        .await;
        it.assert_admitted(&token, &server.key).await;
        // The count of a server that went silent is old.
        it.change(
            "UPDATE listing.server SET players_online = 64, listed = false \
             WHERE id = $1::text::uuid",
            &server.license,
        )
        .await;
        it.assert_admitted(&token, &server.key).await;
    }
}

#[tokio::test]
async fn the_old_key_works_until_the_rotation_is_over() {
    let Some(it) = Services::new("rotation").await else {
        return;
    };
    let (_, token) = it.player().await;
    let server = it.server("old", 0).await;
    let new = it.key("new");
    it.certify(&server.license_key, &new).await;
    it.assert_admitted(&token, &new).await;
    it.assert_admitted(&token, &server.key).await;
    it.change(
        "UPDATE license.license SET previous_until = now() - interval '1 second' WHERE id = $1::text::uuid",
        &server.license,
    )
    .await;
    assert_eq!(
        it.ticket(&token, &server.key).await,
        refused(StatusCode::FORBIDDEN, "server_not_licensed")
    );
}

#[tokio::test]
async fn the_player_needs_a_live_session_and_a_verified_address() {
    let Some(it) = Services::new("player").await else {
        return;
    };
    let (email, token) = it.player().await;
    let server = it.server("server", 0).await;
    let ended = refused(StatusCode::UNAUTHORIZED, "invalid_token");
    // The key of a license is no access token.
    for wrong in ["", "AAAA", &server.license_key] {
        assert_eq!(it.ticket(wrong, &server.key).await, ended);
    }
    let (status, _) = it.ticket(&token, &[0; 32]).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let set = |column: &str| {
        format!("UPDATE account.account SET {column} WHERE email = $1::text::citext")
    };
    it.change(&set("email_verified_at = NULL"), &email).await;
    assert_eq!(
        it.ticket(&token, &server.key).await,
        refused(StatusCode::FORBIDDEN, "email_not_verified")
    );
    it.change(
        &set("email_verified_at = now(), disabled_at = now()"),
        &email,
    )
    .await;
    assert_eq!(it.ticket(&token, &server.key).await, ended);
    it.change(&set("disabled_at = NULL"), &email).await;
    it.assert_admitted(&token, &server.key).await;

    // A logout counts at once, not when the access token expires.
    let (status, _) = it.post("/v1/sessions/revoke", &token, &json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(it.ticket(&token, &server.key).await, ended);
}
