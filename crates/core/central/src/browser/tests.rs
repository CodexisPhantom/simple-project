//! Most of these run against the database of `SIXM_TEST_DATABASE_URL`, and skip without it.

use std::sync::Arc;

use argon2::password_hash::rand_core::{OsRng, RngCore};
use axum::body::{Body, to_bytes};
use axum::http::Request;
use sixm_security::SigningKey;
use sixm_telemetry::clock::VirtualClock;
use tower::ServiceExt;

use super::*;
use crate::app::build_router;
use crate::config::Config;
use crate::signing::SigningKeys;

const NOW_MS: i64 = 1_700_000_000_000;
const OPERATOR: &str = "sentinel-operator@example.test";
const OBSERVED_IP: &str = "198.51.100.0";

struct Setup {
    state: AppState,
    /// The id of the license, as PostgreSQL writes it.
    id: String,
    key: String,
    /// The region of the one server of this test.
    region: String,
}

impl Setup {
    /// One server on the list, seen just now.
    async fn new(test: &str) -> Option<Self> {
        let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
            eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping {test}");
            return None;
        };
        let config = Config {
            database_url,
            pool_size: 2,
            ..Config::default()
        };
        let pool = AppState::connect(&config)
            .await
            .expect("test database")
            .pool;
        let mut seed = [0; 32];
        OsRng.fill_bytes(&mut seed);
        let key = *SigningKey::from_seed(&seed).public_key().as_bytes();
        let region = format!("{:016x}", OsRng.next_u64());
        let row = query(
            "WITH l AS (INSERT INTO license.license (key_hash, server_key, operator_email, \
                 expires_at) VALUES ($2, $1, $3::text::citext, \
                 to_timestamp($4::bigint / 1000.0) + interval '1 day') RETURNING id) \
             INSERT INTO listing.server (id, public_key, name, address, region, tags, \
                 players_online, max_players, protocol_version, info, info_digest, \
                 last_heartbeat_at, observed_ip) \
             SELECT id, $1, 'One Server', '203.0.113.7:30120', $5, '{roleplay,fr}', 3, 64, 1, \
                 '{\"site\": \"example.test\"}', '\\x000102030405060708090a0b0c0d0e0f', \
                 to_timestamp($4::bigint / 1000.0), $6::text::inet FROM l RETURNING id::text",
        )
        .bind(key.to_vec())
        .bind(seed.to_vec())
        .bind(OPERATOR)
        .bind(NOW_MS)
        .bind(&region)
        .bind(OBSERVED_IP)
        .fetch_one(&pool)
        .await
        .expect("a server");
        let clock = Arc::new(VirtualClock::new(0, NOW_MS));
        Some(Self {
            state: AppState::new(pool, SigningKeys::empty(), clock),
            id: row.try_get("id").expect("an id"),
            key: URL_SAFE_NO_PAD.encode(key),
            region,
        })
    }

    async fn get(&self, path: &str) -> (StatusCode, Vec<u8>) {
        let request = Request::get(path).body(Body::empty()).expect("request");
        let app = build_router(self.state.clone());
        let response = app.oneshot(request).await.expect("response");
        let status = response.status();
        let body = to_bytes(response.into_body(), 64 * 1024).await;
        (status, body.expect("body").to_vec())
    }

    async fn page(&self) -> ListingPage {
        let (status, body) = self
            .get(&format!("/v1/servers?region={}", self.region))
            .await;
        assert_eq!(status, StatusCode::OK);
        ListingPage::decode(&body).expect("a page")
    }

    async fn detail(&self, asked: &str) -> (StatusCode, Vec<u8>) {
        self.get(&format!("/v1/servers/{}{asked}", self.key)).await
    }

    async fn change(&self, sql: &str) {
        let done = query(&format!("UPDATE {sql} WHERE id = $1::text::uuid"))
            .bind(&self.id)
            .execute(&self.state.pool)
            .await;
        assert_eq!(done.expect("changed").rows_affected(), 1);
    }
}

/// `services.md` §7 multiplies this number by the servers there are.
/// The client writes what the handler reads.
#[test]
fn a_query_of_the_client_arrives_whole() {
    use sixm_security::services::{BrowseQuery as Asked, Sort as Order};

    let read = |asked: &Asked| {
        let uri = format!("/v1/servers?{}", asked.encode());
        let uri = uri.parse().expect("an address");
        Query::<BrowseQuery>::try_from_uri(&uri).expect("a query").0
    };
    let all = read(&Asked::default());
    assert_eq!((all.page, all.protocol), (0, None));
    assert_eq!((all.region, all.tag, all.name), (None, None, None));
    assert!(matches!(all.sort, Sort::Players));

    let name = Some("50% & Ma\u{e7}\u{e3}=1+1 #?/_\\".to_owned());
    let asked = Asked {
        page: u16::MAX,
        region: Some("eu west".to_owned()),
        tag: Some(String::new()),
        protocol: Some(7),
        name: name.clone(),
        sort: Order::Name,
    };
    let some = read(&asked);
    assert_eq!((some.page, some.protocol), (u16::MAX, Some(7)));
    assert_eq!((some.region, some.tag), (asked.region, asked.tag));
    assert_eq!(some.name, name);
    assert!(matches!(some.sort, Sort::Name));
}

#[test]
fn listing_encoding_is_at_most_230_bytes() {
    let listing = |at: usize| Listing {
        server_key: std::array::from_fn(|byte| (byte * 7 + at) as u8),
        name: "n".repeat(64),
        address: "a".repeat(64),
        region: "r".repeat(8),
        tags: vec!["t".repeat(8); 4],
        players_online: u16::MAX - at as u16,
        max_players: u16::MAX,
        protocol_version: u16::MAX,
        last_seen: u64::MAX - at as u64,
    };
    let size = |count| {
        let page = ListingPage {
            servers: (0..count).map(listing).collect(),
            has_more: true,
        };
        page.encode().len()
    };
    println!("one listing {} bytes, a page {} bytes", size(1), size(50));
    assert!(size(1) <= 230, "{}", size(1));
    assert!(size(50) <= 50 * 230, "{}", size(50));
}

#[tokio::test]
async fn a_page_says_what_the_server_said() {
    let Some(it) = Setup::new("a_page").await else {
        return;
    };
    let page = it.page().await;
    assert!(!page.has_more);
    let [listing] = page.servers.as_slice() else {
        panic!("one server: {page:?}");
    };
    let expected = Listing {
        server_key: public_key(&it.key).expect("a key"),
        name: "One Server".to_owned(),
        address: "203.0.113.7:30120".to_owned(),
        region: it.region.clone(),
        tags: vec!["roleplay".to_owned(), "fr".to_owned()],
        players_online: 3,
        max_players: 64,
        protocol_version: 1,
        last_seen: 1_700_000_000,
    };
    assert_eq!(*listing, expected);
    // The same for a reader's eye.
    let (_, body) = it
        .get(&format!("/v1/servers?format=json&region={}", it.region))
        .await;
    let body: Value = serde_json::from_slice(&body).expect("JSON");
    let expected = json!({"servers": [listing_json(&expected)], "has_more": false});
    assert_eq!(body, expected);
}

#[tokio::test]
async fn detail_returned_when_digest_differs() {
    let Some(it) = Setup::new("detail_returned").await else {
        return;
    };
    let digest: [u8; 16] = std::array::from_fn(|at| at as u8);
    let other = URL_SAFE_NO_PAD.encode([9; 16]);
    for asked in [
        String::new(),
        format!("?digest={other}"),
        "?digest=".to_owned(),
    ] {
        let (status, body) = it.detail(&asked).await;
        assert_eq!(status, StatusCode::OK, "{asked}");
        let detail = ServerDetail::decode(&body).expect("a detail");
        assert_eq!(detail.digest, digest);
        assert_eq!(detail.info, r#"{"site":"example.test"}"#);
    }
    // A row from before the limit.
    it.change("listing.server SET info = jsonb_build_object('a', repeat('x', 1100))")
        .await;
    let (_, body) = it.detail("").await;
    assert_eq!(ServerDetail::decode(&body).expect("a detail").info, "{}");
}

#[tokio::test]
async fn detail_is_empty_when_digest_matches() {
    let Some(it) = Setup::new("detail_is_empty").await else {
        return;
    };
    let digest = URL_SAFE_NO_PAD.encode::<[u8; 16]>(std::array::from_fn(|at| at as u8));
    let answer = it.detail(&format!("?digest={digest}")).await;
    assert_eq!(answer, (StatusCode::NO_CONTENT, Vec::new()));
}

#[tokio::test]
async fn no_private_field_in_response() {
    let Some(it) = Setup::new("no_private_field").await else {
        return;
    };
    let id = crate::session::uuid_number(&it.id).expect("an id");
    let secrets = [
        OPERATOR.as_bytes().to_vec(),
        OBSERVED_IP.as_bytes().to_vec(),
        vec![198, 51, 100, 0],
        it.id.clone().into_bytes(),
        format!("{id:032x}").into_bytes(),
        id.to_le_bytes().to_vec(),
        id.to_be_bytes().to_vec(),
    ];
    for path in [
        format!("/v1/servers?region={}", it.region),
        format!("/v1/servers?format=json&region={}", it.region),
        format!("/v1/servers/{}", it.key),
        format!("/v1/servers/{}?format=json", it.key),
    ] {
        let (status, body) = it.get(&path).await;
        assert_eq!(status, StatusCode::OK);
        for secret in &secrets {
            let is_there = body.windows(secret.len()).any(|part| part == secret);
            assert!(
                !is_there,
                "{path} tells {}",
                String::from_utf8_lossy(secret)
            );
        }
    }
    // The id of the license is no way to a server either.
    let (status, _) = it.get(&format!("/v1/servers/{}", it.id)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn unlicensed_absent() {
    let Some(it) = Setup::new("unlicensed_absent").await else {
        return;
    };
    let now = format!("to_timestamp({NOW_MS} / 1000.0)");
    // Each of these hides the server, and the change after it brings it back.
    for (hide, show) in [
        (
            "license.license SET status = 1",
            "license.license SET status = 0",
        ),
        (
            &*format!("license.license SET expires_at = {now}"),
            &*format!("license.license SET expires_at = {now} + interval '1 second'"),
        ),
        // The license went to another server, and the days of the old key are over.
        (
            &*format!(
                "license.license SET previous_key = server_key, server_key = sha256(server_key), \
                 previous_until = {now}"
            ),
            &*format!("license.license SET previous_until = {now} + interval '1 second'"),
        ),
        (
            "listing.server SET listed = false",
            "listing.server SET listed = true",
        ),
    ] {
        assert_eq!(it.page().await.servers.len(), 1, "before {hide}");
        it.change(hide).await;
        assert!(it.page().await.servers.is_empty(), "{hide}");
        assert_eq!(it.detail("").await.0, StatusCode::NOT_FOUND, "{hide}");
        it.change(show).await;
    }
    assert_eq!(it.page().await.servers.len(), 1);
}
