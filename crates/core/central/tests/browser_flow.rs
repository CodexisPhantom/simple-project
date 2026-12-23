//! Pages, filters and order of the server browser over 2,000 servers, through the router against the
//! throwaway test database.
//!
//! The test skips when `SIXM_TEST_DATABASE_URL` is unset; set it to run it.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use sixm_central::{AppState, Config, SigningKeys, build_router};
use sixm_security::listing::{Listing, ListingPage};
use sixm_telemetry::clock::VirtualClock;
use sqlx_core::query::query;
use sqlx_postgres::PgPool;
use tower::ServiceExt;

const NOW_MS: i64 = 1_600_000_000_000;

struct Browser {
    app: Router,
    /// A tag that only the servers of this run have.
    tag: String,
}

impl Browser {
    async fn get(&self, query: &str) -> (StatusCode, Vec<u8>) {
        // Another address each time: the limit is not what this is about.
        static LAST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x0a00_0000);
        let ip = LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let request = Request::get(format!("/v1/servers{query}"))
            .extension(ConnectInfo(SocketAddr::from((ip.to_be_bytes(), 5000))))
            .body(Body::empty())
            .expect("request");
        let response = self.app.clone().oneshot(request).await.expect("response");
        let status = response.status();
        let body = to_bytes(response.into_body(), 64 * 1024).await;
        (status, body.expect("body").to_vec())
    }

    async fn page(&self, query: &str) -> ListingPage {
        let (status, body) = self.get(&format!("?tag={}{query}", self.tag)).await;
        assert_eq!(status, StatusCode::OK, "{query}");
        ListingPage::decode(&body).expect("a page")
    }

    /// The servers of all pages.
    async fn all(&self, query: &str) -> Vec<Listing> {
        let mut all = Vec::new();
        for number in 0.. {
            let page = self.page(&format!("{query}&page={number}")).await;
            assert!(page.servers.len() == 50 || !page.has_more);
            all.extend(page.servers);
            if !page.has_more {
                break;
            }
        }
        all
    }
}

#[tokio::test]
async fn two_thousand_servers() {
    let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
        eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping the browser flow");
        return;
    };
    let config = Config {
        database_url: database_url.clone(),
        ..Config::default()
    };
    AppState::connect(&config).await.expect("migrated");
    let pool = PgPool::connect(&database_url).await.expect("pool");
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tag = format!(
        "{:016x}",
        nanos as u64 ^ u64::from(std::process::id()) << 48
    );
    // Server n has n % 100 players, every fourth is in us-east, every tenth has another protocol,
    // and the last two were silent for 89 and 91 seconds.
    let seeded = query(
        "WITH n AS (SELECT n, sha256(convert_to($1 || n, 'UTF8')) AS key \
                 FROM generate_series(1, 2000) AS n), \
             l AS (INSERT INTO license.license (key_hash, server_key, operator_email, expires_at) \
                 SELECT key, key, 'operator@example.test', \
                     to_timestamp($2::bigint / 1000.0) + interval '1 day' \
                 FROM n RETURNING id, server_key) \
         INSERT INTO listing.server (id, public_key, name, address, region, tags, players_online, \
             max_players, protocol_version, info_digest, last_heartbeat_at) \
         SELECT l.id, n.key, 'Server ' || lpad(n.n::text, 4, '0'), 'example.test:30120', \
             CASE WHEN n.n % 4 = 0 THEN 'us-east' ELSE 'eu-west' END, ARRAY[$1, 'freeroam'], \
             n.n % 100, 128, CASE WHEN n.n % 10 = 0 THEN 2 ELSE 1 END, '', \
             to_timestamp($2::bigint / 1000.0) - make_interval(secs => \
                 CASE n.n WHEN 1999 THEN 89 WHEN 2000 THEN 91 ELSE 5 END) \
         FROM n JOIN l ON l.server_key = n.key",
    )
    .bind(&tag)
    .bind(NOW_MS)
    .execute(&pool)
    .await
    .expect("seeded");
    assert_eq!(seeded.rows_affected(), 2000);
    let clock = Arc::new(VirtualClock::new(0, NOW_MS));
    let it = Browser {
        app: build_router(AppState::new(pool, SigningKeys::empty(), clock)),
        tag,
    };

    // The first page: fifty servers, the fullest first.
    let (first, second) = (it.page("").await, it.page("&page=1").await);
    assert_eq!((first.servers.len(), first.has_more), (50, true));
    let players: Vec<_> = first.servers.iter().map(|it| it.players_online).collect();
    assert_eq!((players[0], players[19], players[49]), (99, 99, 97));
    let keys = |page: &ListingPage| -> HashSet<_> {
        page.servers.iter().map(|it| it.server_key).collect()
    };
    assert!(keys(&first).is_disjoint(&keys(&second)));

    // Everybody is on one page and only one; the server that was silent for too long is on none.
    let all = it.all("").await;
    let names: HashSet<_> = all.iter().map(|it| it.name.clone()).collect();
    assert_eq!((all.len(), names.len()), (1999, 1999));
    assert!(all.is_sorted_by(|a, b| a.players_online >= b.players_online));
    assert!(names.contains("Server 1999") && !names.contains("Server 2000"));

    let by_name = it.all("&sort=name").await;
    assert_eq!(by_name.len(), 1999);
    assert!(by_name.is_sorted_by(|a, b| a.name < b.name));

    // Number 2000 would be in the first two.
    for (filter, expected) in [
        ("&region=us-east", 499),
        ("&protocol=2", 199),
        ("&name=server%20012", 10),
        ("&name=R%200123", 1),
        ("&region=us-east&protocol=2", 99),
        ("&region=nowhere", 0),
        // Neither of these is a pattern.
        ("&name=%25", 0),
        ("&name=Server_0", 0),
        ("&name=%00", 0),
    ] {
        assert_eq!(it.all(filter).await.len(), expected, "{filter}");
    }
    assert!(it.page("&page=65535").await.servers.is_empty());
    for bad in ["?page=-1", "?page=70000", "?protocol=x", "?sort=age"] {
        assert_eq!(it.get(bad).await.0, StatusCode::BAD_REQUEST, "{bad}");
    }

    let started = Instant::now();
    for _ in 0..100 {
        it.page("").await;
    }
    println!("a page takes {:?}", started.elapsed() / 100);
}
