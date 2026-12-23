//! Every limit of services.md §8 through the router: each request up to the limit gets its usual
//! answer, and the one after it gets `429` with `Retry-After`.
//!
//! Tests skip when `SIXM_TEST_DATABASE_URL` is unset; set it to run them.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sixm_central::{AppState, Config, SigningKeys, build_router};
use sixm_security::SigningKey;
use sixm_security::listing::{
    Heartbeat, ListingMessage, Registration, SIGNATURE_HEADER, ServerStatus, seal,
};
use sixm_telemetry::clock::VirtualClock;
use sqlx_core::query::query;
use sqlx_postgres::PgPool;
use tower::ServiceExt;

const ADMIN: &str = "an-admin-token-of-more-than-32-characters";
const PASSWORD: &str = "correct horse battery staple";
/// Later than in the tests that sweep: a sweep takes every server of an earlier time, and they count.
const NOW_MS: i64 = 1_500_000_000_000;
const SECOND_US: i64 = 1_000_000;

struct Reply {
    status: StatusCode,
    retry_after: Option<u64>,
    body: Vec<u8>,
}

impl Reply {
    fn text(&self, field: &str) -> String {
        let json: Value = serde_json::from_slice(&self.body).expect("JSON");
        json[field].as_str().expect("a text").to_owned()
    }

    fn is_limited(&self) -> bool {
        let is_limited = self.status == StatusCode::TOO_MANY_REQUESTS;
        assert_eq!(is_limited, self.retry_after.is_some());
        is_limited
    }
}

struct Services {
    app: Router,
    pool: PgPool,
    clock: Arc<VirtualClock>,
    run: String,
    /// The last address that asked.
    peer: AtomicU32,
}

impl Services {
    async fn new(test: &str) -> Option<Self> {
        let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
            eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping {test}");
            return None;
        };
        let config = Config {
            database_url: database_url.clone(),
            ..Config::default()
        };
        AppState::connect(&config).await.expect("migrated");
        let pool = PgPool::connect(&database_url).await.expect("pool");
        let clock = Arc::new(VirtualClock::new(0, NOW_MS));
        let mut keys = SigningKeys::empty();
        keys.insert(1, &[0x11; 32]).expect("key");
        keys.insert(32_768, &[0x22; 32]).expect("key");
        let state = AppState::new(pool.clone(), keys, clock.clone());
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Some(Self {
            app: build_router(state.with_admin_token(ADMIN).expect("long enough")),
            pool,
            clock,
            run: format!("limit-{test}-{}-{nanos}", std::process::id()),
            peer: AtomicU32::new(0),
        })
    }

    async fn send(&self, request: axum::http::request::Builder, body: Body) -> Reply {
        let request = request.body(body).expect("request");
        let response = self.app.clone().oneshot(request).await.expect("response");
        let retry_after = response.headers().get(header::RETRY_AFTER);
        let retry_after = retry_after.map(|secs| secs.to_str().expect("text").parse());
        Reply {
            status: response.status(),
            retry_after: retry_after.map(|secs| secs.expect("seconds")),
            body: to_bytes(response.into_body(), 16 * 1024)
                .await
                .expect("body")
                .to_vec(),
        }
    }

    /// An address that did not ask before: no limit for an address gets in the way.
    fn stranger(&self) -> SocketAddr {
        let ip = 0x0a00_0000 + self.peer.fetch_add(1, Ordering::Relaxed);
        SocketAddr::from((ip.to_be_bytes(), 5000))
    }

    async fn post_from(&self, peer: SocketAddr, path: &str, bearer: &str, body: &Value) -> Reply {
        let request = Request::post(path)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
            .extension(ConnectInfo(peer));
        self.send(request, Body::from(body.to_string())).await
    }

    async fn post(&self, path: &str, bearer: &str, body: &Value) -> Reply {
        self.post_from(self.stranger(), path, bearer, body).await
    }

    async fn post_signed<M: ListingMessage>(
        &self,
        path: &str,
        message: &M,
        key: &SigningKey,
    ) -> Reply {
        let (body, signature) = seal(message, |bytes| key.sign(bytes));
        let request = Request::post(path)
            .header(SIGNATURE_HEADER, URL_SAFE_NO_PAD.encode(signature))
            .extension(ConnectInfo(self.stranger()));
        self.send(request, Body::from(body)).await
    }

    /// Logs in a new account.
    async fn login(&self, name: &str) -> Reply {
        let email = format!("{}-{name}@example.test", self.run);
        let body = json!({"email": email, "password": PASSWORD, "display_name": "Player"});
        let registered = self.post("/v1/accounts", "", &body).await;
        assert_eq!(registered.status, StatusCode::ACCEPTED);
        query(
            "UPDATE account.account SET email_verified_at = now() WHERE email = $1::text::citext",
        )
        .bind(&email)
        .execute(&self.pool)
        .await
        .expect("verified");
        let tokens = self.post("/v1/sessions", "", &body).await;
        assert_eq!(tokens.status, StatusCode::OK);
        tokens
    }
}

#[tokio::test]
async fn an_address_has_its_limits() {
    let Some(it) = Services::new("address").await else {
        return;
    };
    for (path, most, retry_after) in [
        ("/v1/accounts", 3, 20 * 60),
        ("/v1/sessions", 30, 2 * 60),
        ("/v1/join-tickets", 60, 1),
        // A route without a limit of its own has the one of all routes.
        ("/v1/licenses/certificates", 300, 1),
        ("/v1/healthz", 300, 1),
    ] {
        let peer = it.stranger();
        for at in 0..most {
            let reply = it.post_from(peer, path, "", &json!({})).await;
            assert!(!reply.is_limited(), "{path} {at}");
        }
        let reply = it.post_from(peer, path, "", &json!({})).await;
        assert!(reply.is_limited(), "{path}");
        assert_eq!(reply.retry_after, Some(retry_after), "{path}");
        let other = it.post(path, "", &json!({})).await;
        assert!(!other.is_limited(), "{path}");
    }

    // Three accounts an hour, but not all day long.
    let peer = it.stranger();
    let mut made = 0;
    for _ in 0..4 {
        for _ in 0..3 {
            let reply = it.post_from(peer, "/v1/accounts", "", &json!({})).await;
            made += u32::from(!reply.is_limited());
        }
        it.clock.advance(3600 * SECOND_US);
    }
    // The day has ten and gives one back every 2.4 hours: 3 + 3 + 3, and 2 in the fourth hour.
    assert_eq!(made, 11);
}

#[tokio::test]
async fn an_account_has_its_limits() {
    let Some(it) = Services::new("account").await else {
        return;
    };
    // Five logins from anywhere, however the address is spelled, and whether it exists or not.
    let name = format!("{}-Nobody@example.test", it.run);
    for at in 0..6 {
        let email = if at % 2 == 0 {
            name.clone()
        } else {
            name.to_uppercase()
        };
        let body = json!({"email": email, "password": PASSWORD});
        let reply = it.post("/v1/sessions", "", &body).await;
        assert_eq!(reply.is_limited(), at == 5, "{at}");
        assert_eq!(reply.retry_after, (at == 5).then_some(3 * 60));
    }

    let tokens = it.login("tickets").await;
    let access = tokens.text("access_token");
    let ask = json!({"server_key": URL_SAFE_NO_PAD.encode(SigningKey::from_seed(&[9; 32]).public_key().as_bytes())});
    for at in 0..21 {
        let reply = it.post("/v1/join-tickets", &access, &ask).await;
        assert_eq!(reply.is_limited(), at == 20, "{at}");
    }
    // Another limit of the same account.
    for at in 0..31 {
        let reply = it.post("/v1/sessions/revoke", &access, &json!({})).await;
        assert_eq!(reply.is_limited(), at == 30, "{at}");
    }
}

#[tokio::test]
async fn a_session_has_sixty_refreshes_an_hour() {
    let Some(it) = Services::new("refresh").await else {
        return;
    };
    let mut token = it.login("refresh").await.text("refresh_token");
    for at in 0..60 {
        let reply = it
            .post("/v1/sessions/refresh", "", &json!({"refresh_token": token}))
            .await;
        assert_eq!(reply.status, StatusCode::OK, "{at}");
        token = reply.text("refresh_token");
    }
    let body = json!({"refresh_token": token});
    let limited = it.post("/v1/sessions/refresh", "", &body).await;
    assert!(limited.is_limited());
    assert_eq!(limited.retry_after, Some(60));
    // The refused token is still good a minute later.
    it.clock.advance(60 * SECOND_US);
    let reply = it.post("/v1/sessions/refresh", "", &body).await;
    assert_eq!(reply.status, StatusCode::OK);
}

#[tokio::test]
async fn a_server_has_its_limits() {
    let Some(it) = Services::new("server").await else {
        return;
    };
    let key = SigningKey::from_seed(&Sha256::digest(&it.run).into());
    let server_key = *key.public_key().as_bytes();
    let operator = json!({"operator_email": "operator@example.test"});
    let license = it.post("/v1/licenses", ADMIN, &operator).await;
    let asked = json!({"server_key": URL_SAFE_NO_PAD.encode(server_key)});
    let answer = it
        .post(
            "/v1/licenses/certificates",
            &license.text("license_key"),
            &asked,
        )
        .await;
    let certificate = URL_SAFE_NO_PAD
        .decode(answer.text("certificate"))
        .expect("base64url");
    let id = license.text("license_id");
    let status = ServerStatus {
        players_online: 1,
        max_players: 64,
        tick_rate: 30,
        protocol_version: 1,
        address: "203.0.113.7:30120".to_owned(),
        region: "eu-west".to_owned(),
        tags: Vec::new(),
    };
    let register = |sequence| Registration {
        certificate: certificate.clone().try_into().expect("135 bytes"),
        server_key,
        sequence,
        name: "Limits".to_owned(),
        info: "{}".to_owned(),
        status: status.clone(),
    };
    // The same message again and again uses up nothing.
    for at in 0..30 {
        let reply = it.post_signed("/v1/servers", &register(1), &key).await;
        let expected = [StatusCode::OK, StatusCode::CONFLICT][usize::from(at > 0)];
        assert_eq!(reply.status, expected, "{at}");
    }
    for sequence in 2..=11 {
        let reply = it
            .post_signed("/v1/servers", &register(sequence), &key)
            .await;
        assert_eq!(reply.is_limited(), sequence == 11, "{sequence}");
    }

    let path = format!("/v1/servers/{id}/heartbeat");
    let beat = |sequence| Heartbeat {
        server_id: u128::from_str_radix(&id.replace('-', ""), 16).expect("an id"),
        sequence,
        status: status.clone(),
    };
    for sequence in 12..=18 {
        let reply = it.post_signed(&path, &beat(sequence), &key).await;
        assert_eq!(reply.is_limited(), sequence == 18, "{sequence}");
        let again = it.post_signed(&path, &beat(12), &key).await;
        assert_eq!(again.status, StatusCode::CONFLICT);
    }
    it.clock.advance(10 * SECOND_US);
    let reply = it.post_signed(&path, &beat(18), &key).await;
    assert_eq!(reply.status, StatusCode::OK);
}
