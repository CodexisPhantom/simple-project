//! The life of a server on the master list, from the license to the sweep, through the public API
//! against the throwaway test database.
//!
//! The test skips when `SIXM_TEST_DATABASE_URL` is unset; set it to run it.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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
    Delist, Heartbeat, HeartbeatAck, ListingMessage, Registered, Registration, SIGNATURE_HEADER,
    ServerStatus, seal,
};
use sixm_telemetry::clock::VirtualClock;
use sqlx_core::query::query;
use sqlx_core::row::Row;
use sqlx_postgres::PgPool;
use tower::ServiceExt;

const ADMIN: &str = "an-admin-token-of-more-than-32-characters";
/// Long ago, so that the sweep does not touch the servers of other tests.
const NOW_MS: i64 = 900_000_000_000;

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, Vec<u8>) {
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let body = to_bytes(response.into_body(), 16 * 1024)
        .await
        .expect("body");
    (status, body.to_vec())
}

async fn post_json(app: &Router, path: &str, bearer: &str, body: &Value) -> Value {
    let request = Request::post(path)
        .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("request");
    let (status, body) = send(app, request).await;
    assert!(status.is_success(), "{path}: {status}");
    serde_json::from_slice(&body).expect("JSON")
}

async fn post<M: ListingMessage>(
    app: &Router,
    path: &str,
    message: &M,
    key: &SigningKey,
) -> (StatusCode, Vec<u8>) {
    let (body, signature) = seal(message, |bytes| key.sign(bytes));
    let peer: SocketAddr = "[2001:db8:1:2:3:4:5:6]:5000".parse().expect("address");
    let request = Request::post(path)
        .extension(ConnectInfo(peer))
        .header(SIGNATURE_HEADER, URL_SAFE_NO_PAD.encode(signature))
        .body(Body::from(body))
        .expect("request");
    send(app, request).await
}

fn status(players_online: u16) -> ServerStatus {
    ServerStatus {
        players_online,
        max_players: 64,
        tick_rate: 30,
        protocol_version: 1,
        address: "203.0.113.7:30120".to_owned(),
        region: "eu-west".to_owned(),
        tags: vec!["roleplay".to_owned()],
    }
}

#[tokio::test]
async fn register_heartbeat_delist_and_sweep() {
    let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
        eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping the listing flow");
        return;
    };
    let config = Config {
        database_url: database_url.clone(),
        ..Config::default()
    };
    AppState::connect(&config).await.expect("migrated");
    let pool = PgPool::connect(&database_url).await.expect("pool");
    let clock = Arc::new(VirtualClock::new(0, NOW_MS));
    let mut keys = SigningKeys::empty();
    keys.insert(32_768, &[0x22; 32]).expect("key");
    let state = AppState::new(pool.clone(), keys, clock.clone())
        .with_admin_token(ADMIN)
        .expect("long enough");
    let app = build_router(state.clone());

    // A license, and a certificate for the key of the server.
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seed = Sha256::digest(format!("listing {nanos} {}", std::process::id()));
    let key = SigningKey::from_seed(&seed.into());
    let server_key = *key.public_key().as_bytes();
    let license = json!({"operator_email": "operator@example.test"});
    let license = post_json(&app, "/v1/licenses", ADMIN, &license).await;
    let license_key = license["license_key"].as_str().expect("a key");
    let asked = json!({"server_key": URL_SAFE_NO_PAD.encode(server_key)});
    let answer = post_json(&app, "/v1/licenses/certificates", license_key, &asked).await;
    let certificate = answer["certificate"].as_str().expect("a certificate");
    let certificate = URL_SAFE_NO_PAD.decode(certificate).expect("base64url");

    // Registered twice: one row, the same id.
    let mut registration = Registration {
        sequence: 1,
        certificate: certificate.try_into().expect("135 bytes"),
        server_key,
        name: "Test server".to_owned(),
        info: "{}".to_owned(),
        status: status(0),
    };
    let mut ids = Vec::new();
    for sequence in [1, 2] {
        registration.sequence = sequence;
        let (status, body) = post(&app, "/v1/servers", &registration, &key).await;
        assert_eq!(status, StatusCode::OK);
        ids.push(Registered::decode(&body).expect("an answer").server_id);
    }
    assert_eq!(ids[0], ids[1]);
    let server_id = ids[0];
    let row = async || {
        query(
            "SELECT count(*) OVER () AS rows, players_online, listed, host(observed_ip) AS ip \
             FROM listing.server WHERE public_key = $1",
        )
        .bind(server_key.to_vec())
        .fetch_one(&pool)
        .await
        .expect("row")
    };
    assert_eq!(row().await.get::<i64, _>("rows"), 1);

    let beat = format!("/v1/servers/{server_id:032x}/heartbeat");
    for sequence in 3..6 {
        clock.advance(30_000_000);
        let message = Heartbeat {
            server_id,
            sequence,
            status: status(sequence as u16),
        };
        // Somebody else cannot speak for this server.
        let stranger = SigningKey::from_seed(&[1; 32]);
        let (spoofed, _) = post(&app, &beat, &message, &stranger).await;
        assert_eq!(spoofed, StatusCode::UNAUTHORIZED);
        let (status, body) = post(&app, &beat, &message, &key).await;
        assert_eq!(status, StatusCode::OK);
        assert!(HeartbeatAck::decode(&body).expect("an answer").listed);
    }
    assert_eq!(row().await.get::<i32, _>("players_online"), 5);
    assert_eq!(row().await.get::<String, _>("ip"), "2001:db8:1:2::");

    let delist = Delist {
        server_id,
        sequence: 6,
    };
    let path = format!("/v1/servers/{server_id:032x}/delist");
    let (status, _) = post(&app, &path, &delist, &key).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(!row().await.get::<bool, _>("listed"));

    // Back on the list, and then silent: the sweeper takes it off.
    registration.sequence = 7;
    let (status, _) = post(&app, "/v1/servers", &registration, &key).await;
    assert_eq!(status, StatusCode::OK);
    assert!(row().await.get::<bool, _>("listed"));
    clock.advance(91_000_000);
    state.spawn_workers();
    let swept = async {
        while row().await.get::<bool, _>("listed") {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), swept)
        .await
        .expect("the sweeper runs");
}
