use std::collections::BTreeSet;

use axum::Router;
use axum::body::Body;
use sixm_telemetry::clock::VirtualClock;
use tower::ServiceExt;

use super::*;
use crate::app::build_router;
use crate::metrics::Metrics;
use crate::signing::SigningKeys;

const ALL: [Limit; 15] = [
    Limit::Address,
    Limit::AccountsHour,
    Limit::AccountsDay,
    Limit::LoginAddress,
    Limit::LoginAccount,
    Limit::Refresh,
    Limit::Revoke,
    Limit::TicketAddress,
    Limit::TicketAccount,
    Limit::Register,
    Limit::Heartbeat,
    Limit::Browse,
    Limit::Verify,
    Limit::ResetAddress,
    Limit::ResetAccount,
];

/// The services without a database.
fn services(clock: Arc<dyn Clock>) -> AppState {
    let pool = sqlx_postgres::PgPoolOptions::new()
        .acquire_timeout(Duration::from_millis(50))
        .connect_lazy("postgres://sixm:sixm@127.0.0.1:1/sixm_services")
        .expect("pool");
    AppState::new(pool, SigningKeys::empty(), clock)
}

async fn post(app: &Router, path: &str, peer: &str, forwarded_for: Option<&str>) -> Response {
    let peer: SocketAddr = peer.parse().expect("address");
    let mut request = Request::post(path)
        .header(header::CONTENT_TYPE, "application/json")
        .extension(ConnectInfo(peer));
    if let Some(address) = forwarded_for {
        request = request.header("x-forwarded-for", address);
    }
    let request = request.body(Body::from("{}")).expect("request");
    app.clone().oneshot(request).await.expect("response")
}

#[test]
fn bucket_refill_with_injected_clock() {
    assert_eq!(
        ALL.map(|limit| limit as u8).to_vec(),
        (0..15).collect::<Vec<_>>()
    );
    for limit in ALL {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let limiter = Limiter::new(Arc::clone(&clock) as Arc<dyn Clock>);
        let RatePolicy {
            permits,
            period_secs,
            ..
        } = limit.policy();
        let one_us = i64::from(period_secs) * 1_000_000 / i64::from(permits);
        for _ in 0..permits {
            assert_eq!(limiter.take(limit, "me"), Ok(()), "{limit:?}");
        }
        let refused = limiter.take(limit, "me").expect_err("one too many");
        let secs = u64::from(period_secs.div_ceil(permits));
        assert_eq!(refused.retry_after_secs, secs, "{limit:?}");
        assert_eq!(limiter.take(limit, "you"), Ok(()), "{limit:?}");

        // One is back after its part of the period, and not before.
        clock.advance(one_us - 1);
        assert!(limiter.take(limit, "me").is_err(), "{limit:?}");
        clock.advance(1);
        assert_eq!(limiter.take(limit, "me"), Ok(()), "{limit:?}");
        assert!(limiter.take(limit, "me").is_err(), "{limit:?}");

        // All are back after the period, and no more than all.
        clock.advance(i64::from(period_secs) * 3_000_000);
        for _ in 0..permits {
            assert_eq!(limiter.take(limit, "me"), Ok(()), "{limit:?}");
        }
        assert!(limiter.take(limit, "me").is_err(), "{limit:?}");
    }
}

/// Going away does not give back what is used up.
#[test]
fn a_count_is_forgotten_only_when_it_is_whole_again() {
    for limit in ALL {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let limiter = Limiter::new(Arc::clone(&clock) as Arc<dyn Clock>);
        let sweep = || -> usize {
            let sweep = |(_, counts): &(u32, Mutex<RateLimiter>)| locked(counts).sweep();
            limiter.counts.iter().map(sweep).sum()
        };
        for _ in 0..limit.policy().permits {
            limiter.take(limit, "me").expect("room");
        }
        clock.advance(i64::from(limit.policy().period_secs) * 1_000_000 - 1);
        assert_eq!(sweep(), 0, "{limit:?}");
        clock.advance(i64::from(DAY) * 1_000_000);
        assert_eq!(sweep(), 1, "{limit:?}");
    }
}

#[test]
fn an_address_counts_as_what_one_line_has() {
    let of = |ip: &str| subject(ip.parse().expect("address"));
    assert_ne!(of("203.0.113.7"), of("203.0.113.8"));
    assert_eq!(of("203.0.113.7"), of("::ffff:203.0.113.7"));
    assert_eq!(of("2001:db8:1:2::1"), of("2001:db8:1:2:ffff::9"));
    assert_ne!(of("2001:db8:1:2::1"), of("2001:db8:1:3::1"));
}

#[tokio::test]
async fn forwarded_for_is_ignored() {
    let app = build_router(services(Arc::new(VirtualClock::new(0, 0))));
    let mut limited = 0;
    for last in 0..10 {
        let forwarded = format!("198.51.100.{last}");
        let peer = "203.0.113.7:5000";
        let response = post(&app, "/v1/accounts", peer, Some(&forwarded)).await;
        limited += u32::from(response.status() == StatusCode::TOO_MANY_REQUESTS);
    }
    assert_eq!(limited, 7, "three an hour, whatever the header says");
    let other = post(&app, "/v1/accounts", "203.0.113.8:5000", None).await;
    assert_eq!(other.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn every_route_counts_for_the_address() {
    let app = build_router(services(Arc::new(VirtualClock::new(0, 0))));
    let peer = "203.0.113.7:5000";
    // Also a route that nobody gave a limit, and one that does not exist.
    for at in 0..300 {
        let path = ["/v1/licenses", "/v1/nothing"][at % 2];
        let status = post(&app, path, peer, None).await.status();
        assert_ne!(status, StatusCode::TOO_MANY_REQUESTS, "{at}");
    }
    for path in ["/v1/licenses", "/v1/nothing", "/v1/servers"] {
        let response = post(&app, path, peer, None).await;
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS, "{path}");
        assert_eq!(response.headers()[header::RETRY_AFTER], "1");
    }
}

#[tokio::test]
async fn hash_saturation_is_503() {
    let state = services(Arc::new(VirtualClock::new(0, 0)));
    let taken = state.hash_slots.take_all();
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    assert_eq!(taken.len(), 2 * cores);
    let app = build_router(state);
    let request = Request::post("/v1/accounts")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            r#"{"email":"a@example.test","password":"correct horse","display_name":"A"}"#,
        ))
        .expect("request");
    let response = app.oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()[header::RETRY_AFTER], "1");
}

#[tokio::test]
async fn a_slot_is_free_after_its_hash() {
    let slots = HashSlots::new(&Metrics::new());
    let free = slots.free.available_permits();
    let before = slots.in_use.get();
    assert!(matches!(slots.run(|| Ok(7)).await, Some(Ok(7))));
    // Not even a panic keeps one.
    let failed = slots.run(|| -> Result<()> { panic!("a test") }).await;
    assert!(matches!(failed, Some(Err(_))));
    assert_eq!(slots.free.available_permits(), free);
    assert_eq!(slots.in_use.get(), before);
}

/// The routes that answer with a credential, or read one.
#[tokio::test]
async fn no_store_on_credential_routes() {
    let app = build_router(services(Arc::new(VirtualClock::new(0, 0))));
    let mut statuses = BTreeSet::new();
    for path in [
        "/v1/accounts",
        "/v1/accounts/verify",
        "/v1/accounts/password-resets",
        "/v1/accounts/password-resets/0",
        "/v1/sessions",
        "/v1/sessions/refresh",
        "/v1/sessions/revoke",
        "/v1/licenses",
        "/v1/licenses/0/revoke",
        "/v1/licenses/certificates",
        "/v1/join-tickets",
    ] {
        // Until the address has used up its limit as well.
        for _ in 0..40 {
            let response = post(&app, path, "203.0.113.7:5000", None).await;
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            assert_ne!(response.status(), StatusCode::NOT_FOUND, "{path}");
            statuses.insert(response.status());
        }
    }
    assert!(statuses.contains(&StatusCode::TOO_MANY_REQUESTS));
}

/// A thousand logins at once from one address: thirty get as far as a hash, and only as many at a
/// time as there are slots.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_burst_of_logins_stays_bounded() {
    let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
        eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping the burst");
        return;
    };
    let config = crate::Config {
        database_url,
        ..crate::Config::default()
    };
    let state = AppState::connect(&config).await.expect("test database");
    let slots = state.hash_slots.clone();
    let app = build_router(state);
    let burst: Vec<_> = (0..1000)
        .map(|at| {
            let peer: SocketAddr = "203.0.113.7:5000".parse().expect("address");
            let request = Request::post("/v1/sessions")
                .header(header::CONTENT_TYPE, "application/json")
                .extension(ConnectInfo(peer))
                .body(Body::from(format!(
                    r#"{{"email":"burst-{at}@example.test","password":"wrong password"}}"#
                )))
                .expect("request");
            let app = app.clone();
            tokio::spawn(async move { app.oneshot(request).await.expect("response").status() })
        })
        .collect();
    let mut most = 0;
    while !burst.iter().all(tokio::task::JoinHandle::is_finished) {
        most = most.max(slots.in_use.get());
        tokio::time::sleep(Duration::from_micros(200)).await;
    }
    let mut counts = std::collections::BTreeMap::new();
    for request in burst {
        *counts
            .entry(request.await.expect("no panic").as_u16())
            .or_insert(0) += 1;
    }
    println!("{counts:?}, at most {most} hashes at once");
    assert_eq!(counts.remove(&429), Some(970), "{counts:?}");
    // A login without a slot is told to come back; the services themselves never fail.
    assert!(
        counts.keys().all(|status| [401, 503].contains(status)),
        "{counts:?}"
    );
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    assert!(
        (1..=2 * cores).contains(&usize::try_from(most).expect("a count")),
        "{most}"
    );
}
