//! The load the services promise to carry (services.md §6): servers that send a heartbeat every 30
//! seconds, and 500 browsers that ask for a page twice a minute, at the same time, through the router
//! against a real database.
//!
//! ```text
//! SIXM_TEST_DATABASE_URL=... cargo test --release -p sixm-central --test loadtest -- --ignored --nocapture
//! ```
//!
//! `SIXM_LOADTEST_SERVERS` (2000) and `SIXM_LOADTEST_SECS` (60) change the run. Up to 2,000 servers it
//! has to pass; above that it only measures. It prints one JSON object, and writes it to
//! `target/loadtest-<unix>.json`. The database must be one that may be thrown away.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sixm_central::{AppState, Config, build_router};
use sixm_security::SigningKey;
use sixm_security::listing::{Heartbeat, SIGNATURE_HEADER, ServerStatus, seal};
use sqlx_core::query::query;
use sqlx_core::row::Row;
use sqlx_postgres::PgPool;
use tokio::task::JoinSet;
use tokio::time::Instant;
use tower::ServiceExt;

const HEARTBEAT_EVERY: Duration = Duration::from_secs(30);
const BROWSERS: u32 = 500;
const PAGE_EVERY: Duration = Duration::from_secs(30);
/// Memory is read this many times, evenly over the run.
const MEMORY_SAMPLES: u32 = 6;

fn setting(name: &str, default: u32) -> u32 {
    std::env::var(name).map_or(default, |text| text.parse().expect(name))
}

/// Sends one request from an address of its own and returns the status and how long it took.
async fn send(app: Router, mut request: Request<Body>, from: u32) -> (StatusCode, Duration) {
    let peer = SocketAddr::from((from.to_be_bytes(), 5000));
    request.extensions_mut().insert(ConnectInfo(peer));
    let started = Instant::now();
    let response = app.oneshot(request).await.expect("response");
    let status = response.status();
    to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("body");
    (status, started.elapsed())
}

/// Starts request number `n` at `n * apart`, however long the ones before take, and waits for all.
async fn at_a_steady_rate<F>(
    count: u32,
    apart: Duration,
    mut request: impl FnMut(u32) -> F,
) -> Vec<(StatusCode, Duration)>
where
    F: Future<Output = (StatusCode, Duration)> + Send + 'static,
{
    let (start, mut running, mut answers) = (Instant::now(), JoinSet::new(), Vec::new());
    for n in 0..count {
        tokio::time::sleep_until(start + apart * n).await;
        running.spawn(request(n));
        // Taken out at once, or the memory of the finished ones would count as that of the services.
        while let Some(answer) = running.try_join_next() {
            answers.push(answer.expect("an answer"));
        }
    }
    answers.extend(running.join_all().await);
    answers
}

fn summary(answers: &[(StatusCode, Duration)]) -> Value {
    let mut took: Vec<_> = answers.iter().map(|(_, took)| *took).collect();
    took.sort_unstable();
    let ms = |at: usize| took[at.min(took.len() - 1)].as_secs_f64() * 1000.0;
    json!({
        "requests": answers.len(),
        "not_ok": answers.iter().filter(|(status, _)| *status != StatusCode::OK).count(),
        "p50_ms": ms(took.len() / 2),
        "p99_ms": ms(took.len() * 99 / 100),
        "max_ms": ms(took.len() - 1),
    })
}

/// Memory of this process in MiB: the services, and the driver with them.
fn memory_mib() -> u64 {
    let pid = std::process::id().to_string();
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &pid])
        .output()
        .expect("ps");
    let text = String::from_utf8(output.stdout).expect("text");
    text.trim().parse::<u64>().expect("a number") / 1024
}

/// Rows written so far, and the CPU time of the container of the database in microseconds, if the
/// database may read it.
async fn database_work(pool: &PgPool) -> (i64, Option<i64>) {
    let rows = query(
        "SELECT (tup_inserted + tup_updated + tup_deleted)::bigint FROM pg_stat_database \
         WHERE datname = current_database()",
    )
    .fetch_one(pool)
    .await
    .expect("statistics");
    let cpu = query(
        "SELECT substring(pg_read_file('/sys/fs/cgroup/cpu.stat') from 'usage_usec (\\d+)')::bigint",
    )
    .fetch_one(pool)
    .await;
    (rows.get(0), cpu.ok().and_then(|row| row.get(0)))
}

/// Puts `count` servers on the list and returns their ids and keys.
async fn seed(pool: &PgPool, count: u32) -> Vec<(u128, SigningKey)> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("after 1970")
        .as_nanos();
    let keys: Vec<_> = (0..count)
        .map(|n| SigningKey::from_seed(&Sha256::digest(format!("load {nanos} {n}")).into()))
        .collect();
    let public: Vec<_> = keys
        .iter()
        .map(|key| key.public_key().as_bytes().to_vec())
        .collect();
    let rows = query(
        "WITH k AS (SELECT key, n FROM unnest($1::bytea[]) WITH ORDINALITY AS k(key, n)), \
             l AS (INSERT INTO license.license (key_hash, server_key, operator_email, expires_at) \
                 SELECT key, key, 'operator@example.test', now() + interval '1 day' FROM k \
                 RETURNING id, server_key), \
             s AS (INSERT INTO listing.server (id, public_key, name, address, region, \
                 protocol_version, info_digest) \
                 SELECT l.id, k.key, 'Load ' || k.n, 'example.test:30120', 'eu-west', 1, '' \
                 FROM k JOIN l ON l.server_key = k.key) \
         SELECT replace(l.id::text, '-', '') AS id FROM l JOIN k ON k.key = l.server_key ORDER BY k.n",
    )
    .bind(public)
    .fetch_all(pool)
    .await
    .expect("seeded");
    let ids = rows
        .iter()
        .map(|row| u128::from_str_radix(row.get("id"), 16).expect("an id"));
    ids.zip(keys).collect()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a load run of a minute or more: by hand"]
async fn heartbeats_and_browsers() {
    let database_url = std::env::var("SIXM_TEST_DATABASE_URL").expect("SIXM_TEST_DATABASE_URL");
    let servers = setting("SIXM_LOADTEST_SERVERS", 2000);
    let secs = setting("SIXM_LOADTEST_SECS", 60);
    let config = Config {
        database_url: database_url.clone(),
        ..Config::default()
    };
    let state = AppState::connect(&config).await.expect("migrated");
    let seeding = PgPool::connect(&database_url).await.expect("pool");
    let fleet = Arc::new(seed(&seeding, servers).await);
    // A connection reports the rows it wrote when it ends: these are not part of the run.
    seeding.close().await;
    let pool = PgPool::connect(&database_url).await.expect("pool");
    let app = build_router(state.clone());
    state.spawn_workers();

    let run = Duration::from_secs(secs.into());
    let before = database_work(&pool).await;
    let started = Instant::now();
    let memory = tokio::spawn(async move {
        let mut samples = Vec::new();
        for n in 1..=MEMORY_SAMPLES {
            tokio::time::sleep_until(started + run * n / MEMORY_SAMPLES).await;
            samples.push(memory_mib());
        }
        samples
    });

    let beats = servers * secs / HEARTBEAT_EVERY.as_secs() as u32;
    let beating = at_a_steady_rate(beats, HEARTBEAT_EVERY / servers, |n| {
        let (app, fleet) = (app.clone(), Arc::clone(&fleet));
        async move {
            let (id, key) = &fleet[(n % servers) as usize];
            let message = Heartbeat {
                server_id: *id,
                sequence: u64::from(n / servers) + 1,
                status: ServerStatus {
                    players_online: (n % 128) as u16,
                    max_players: 128,
                    tick_rate: 30,
                    protocol_version: 1,
                    address: "example.test:30120".to_owned(),
                    region: "eu-west".to_owned(),
                    // The largest message there is.
                    tags: (0..8).map(|tag| format!("a-long-tag-of-1{tag}")).collect(),
                },
            };
            let (body, signature) = seal(&message, |bytes| key.sign(bytes));
            let request = Request::post(format!("/v1/servers/{id:032x}/heartbeat"))
                .header(SIGNATURE_HEADER, URL_SAFE_NO_PAD.encode(signature))
                .body(Body::from(body))
                .expect("request");
            send(app, request, 0x0a00_0000 + n % servers).await
        }
    });
    let pages = BROWSERS * secs / PAGE_EVERY.as_secs() as u32;
    let browsing = at_a_steady_rate(pages, PAGE_EVERY / BROWSERS, |n| {
        let request = Request::get(format!("/v1/servers?page={}", n % 4))
            .body(Body::empty())
            .expect("request");
        send(app.clone(), request, 0xac10_0000 + n % BROWSERS)
    });
    let (beating, browsing) = tokio::join!(beating, browsing);
    let took = started.elapsed().as_secs_f64();
    let memory = memory.await.expect("samples");
    // PostgreSQL adds up its statistics once a second.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let after = database_work(&pool).await;

    // Every server is on the list, with the sequence of its last heartbeat.
    let ids: Vec<_> = fleet.iter().map(|(id, _)| format!("{id:032x}")).collect();
    let lost: i64 = query(
        "SELECT count(*) FROM listing.server WHERE id = ANY($1::text[]::uuid[]) \
             AND NOT (listed AND last_sequence = $2)",
    )
    .bind(&ids)
    .bind(i64::from(beats / servers))
    .fetch_one(&pool)
    .await
    .expect("a count")
    .get(0);
    // The next run must not find these on the list.
    for sql in [
        "DELETE FROM listing.server WHERE id = ANY($1::text[]::uuid[])",
        "DELETE FROM license.license WHERE id = ANY($1::text[]::uuid[])",
    ] {
        query(sql).bind(&ids).execute(&pool).await.expect("deleted");
    }
    query("VACUUM listing.server, license.license")
        .execute(&pool)
        .await
        .expect("vacuumed");

    let cpu = before.1.zip(after.1);
    let report = json!({
        "servers": servers,
        "secs": secs,
        "optimized": !cfg!(debug_assertions),
        "heartbeats": summary(&beating),
        "pages": summary(&browsing),
        "servers_lost": lost,
        "memory_mib": memory,
        "database_rows_per_s": (after.0 - before.0) as f64 / took,
        "database_cpu_percent_of_a_core":
            cpu.map(|(before, after)| (after - before) as f64 / took / 10_000.0),
    });
    let text = serde_json::to_string_pretty(&report).expect("JSON");
    println!("{text}");
    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("after 1970");
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .with_file_name(format!("loadtest-{}.json", unix.as_secs()));
    std::fs::write(&path, text).expect("written");
    println!("written to {}", path.display());

    if servers > 2000 {
        return;
    }
    let number = |field: &str| {
        report
            .pointer(field)
            .and_then(Value::as_f64)
            .expect("a number")
    };
    assert_eq!(number("/heartbeats/not_ok") + number("/pages/not_ok"), 0.0);
    assert_eq!(lost, 0);
    assert!(number("/heartbeats/p99_ms") < 50.0);
    assert!(number("/pages/p99_ms") < 100.0);
    if let Some(cpu) = report["database_cpu_percent_of_a_core"].as_f64() {
        assert!(cpu < 25.0);
    }
    // From the middle on: by then everybody was there once, and has a place in the rate limits.
    let (middle, last) = (memory[memory.len() / 2 - 1], memory[memory.len() - 1]);
    assert!(last * 10 <= middle * 11, "memory grows: {memory:?}");
}
