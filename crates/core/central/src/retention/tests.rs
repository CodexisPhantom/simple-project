//! These run against the database of `SIXM_TEST_DATABASE_URL`, and skip without it.

use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use sixm_telemetry::clock::VirtualClock;
use sqlx_core::row::Row;
use tower::ServiceExt;
use zeroize::Zeroizing;

use super::*;
use crate::app::build_router;
use crate::config::{Config, SigningKeyEntry};
use crate::mail::tests::Log;

/// Long ago, so that a pass at this time does not touch the rows of other tests.
const NOW_MS: i64 = 1_100_000_000_000;
const PASSWORD: &str = "correct horse battery staple";

/// A pass is for the whole database, so one test at a time moves the clock.
static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Setup {
    state: AppState,
    clock: Arc<VirtualClock>,
    _alone: tokio::sync::MutexGuard<'static, ()>,
}

impl Setup {
    async fn new(test: &str) -> Option<Self> {
        let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
            eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping {test}");
            return None;
        };
        let alone = ALONE.lock().await;
        let config = Config {
            database_url,
            pool_size: 2,
            argon2_memory_kib: 64,
            argon2_iterations: 1,
            signing_keys: vec![SigningKeyEntry {
                kid: 1,
                secret: Zeroizing::new([0x11; 32]),
            }],
            ..Config::default()
        };
        let mut state = AppState::connect(&config).await.expect("test database");
        let clock = Arc::new(VirtualClock::new(0, NOW_MS));
        state.clock = clock.clone();
        Some(Self {
            state,
            clock,
            _alone: alone,
        })
    }

    /// Runs `sql`, which returns one text, at the time of the clock.
    async fn insert(&self, sql: &str, on: &str) -> String {
        let row = query(sql)
            .bind(self.state.clock.unix_ms())
            .bind(on)
            .fetch_one(&self.state.pool)
            .await
            .expect("a row");
        row.try_get(0).expect("a text")
    }

    async fn count(&self, sql: &str, id: &str) -> i64 {
        let row = query(sql).bind(id).fetch_one(&self.state.pool).await;
        row.expect("a count").try_get(0).expect("a number")
    }

    /// Moves the clock to `age_ms` after the start and runs a pass.
    async fn pass_at(&self, age_ms: i64) {
        let ahead = NOW_MS + age_ms - self.state.clock.unix_ms();
        self.clock.advance(ahead * 1000);
        pass(&self.state).await.expect("a pass");
    }

    async fn send(
        &self,
        method: &str,
        path: &str,
        bearer: &str,
        body: &Value,
    ) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {bearer}"))
            .body(Body::from(body.to_string()))
            .expect("request");
        let app = build_router(self.state.clone());
        let response = app.oneshot(request).await.expect("response");
        let status = response.status();
        let body = to_bytes(response.into_body(), 4096).await.expect("body");
        (status, serde_json::from_slice(&body).unwrap_or_default())
    }
}

/// A row, and how to count it by the text that adding it returned.
struct Kept {
    what: &'static str,
    add: &'static str,
    count: &'static str,
    /// How long it stays, or `None` for ever.
    ms: Option<i64>,
}

const MINUTE_MS: i64 = 60 * 1000;

const ROWS: [Kept; 13] = [
    Kept {
        what: "a code nobody used",
        add: "INSERT INTO account.email_verification (account_id, secret_hash, expires_at) \
              SELECT $2::text::uuid, sha256(gen_random_uuid()::text::bytea), \
                  to_timestamp($1::bigint / 1000.0) + interval '1 day' RETURNING id::text",
        count: "SELECT count(*) FROM account.email_verification WHERE id = $1::text::uuid",
        ms: Some(DAY_MS),
    },
    Kept {
        what: "a used code",
        add: "INSERT INTO account.email_verification (account_id, secret_hash, expires_at, consumed_at) \
              SELECT $2::text::uuid, sha256(gen_random_uuid()::text::bytea), \
                  to_timestamp($1::bigint / 1000.0) + interval '1 day', \
                  to_timestamp($1::bigint / 1000.0) RETURNING id::text",
        count: "SELECT count(*) FROM account.email_verification WHERE id = $1::text::uuid",
        ms: Some(60 * MINUTE_MS),
    },
    Kept {
        what: "a reset nobody used",
        add: "INSERT INTO account.password_reset (account_id, secret_hash, expires_at) \
              SELECT $2::text::uuid, sha256(gen_random_uuid()::text::bytea), \
                  to_timestamp($1::bigint / 1000.0) + interval '30 minutes' RETURNING id::text",
        count: "SELECT count(*) FROM account.password_reset WHERE id = $1::text::uuid",
        ms: Some(30 * MINUTE_MS),
    },
    Kept {
        what: "a used reset",
        add: "INSERT INTO account.password_reset (account_id, secret_hash, expires_at, consumed_at) \
              SELECT $2::text::uuid, sha256(gen_random_uuid()::text::bytea), \
                  to_timestamp($1::bigint / 1000.0) + interval '1 day', \
                  to_timestamp($1::bigint / 1000.0) RETURNING id::text",
        count: "SELECT count(*) FROM account.password_reset WHERE id = $1::text::uuid",
        ms: Some(60 * MINUTE_MS),
    },
    Kept {
        what: "a session and its network",
        add: "INSERT INTO session.session (chain_id, account_id, refresh_hash, expires_at, client_ip) \
              SELECT gen_random_uuid(), $2::text::uuid, sha256(gen_random_uuid()::text::bytea), \
                  to_timestamp($1::bigint / 1000.0) + interval '30 days', '198.51.100.0' \
              RETURNING id::text",
        count: "SELECT count(client_ip) FROM session.session WHERE id = $1::text::uuid",
        ms: Some(30 * DAY_MS),
    },
    Kept {
        what: "a mail that was sent",
        add: "INSERT INTO account.mail_job (to_address, template, payload, created_at, sent_at) \
              SELECT 'sent@example.test', $2, '{}', to_timestamp($1::bigint / 1000.0), \
                  to_timestamp($1::bigint / 1000.0) RETURNING id::text",
        count: "SELECT count(*) FROM account.mail_job WHERE id = $1::text::uuid",
        ms: Some(30 * DAY_MS),
    },
    Kept {
        what: "the network of a server that left",
        add: "WITH l AS (INSERT INTO license.license (key_hash, operator_email, expires_at) \
                  VALUES (sha256(gen_random_uuid()::text::bytea), 'operator@example.test', \
                      to_timestamp($1::bigint / 1000.0) + interval '1 year') RETURNING id) \
              INSERT INTO listing.server (id, public_key, name, address, region, protocol_version, \
                  info_digest, last_heartbeat_at, observed_ip, listed) \
              SELECT id, '\\x00', $2, 'a:1', 'eu', 1, '\\x00', to_timestamp($1::bigint / 1000.0), \
                  '198.51.100.0', false FROM l RETURNING id::text",
        count: "SELECT count(observed_ip) FROM listing.server WHERE id = $1::text::uuid",
        ms: Some(7 * DAY_MS),
    },
    Kept {
        what: "the operator of a revoked license",
        add: "INSERT INTO license.license (key_hash, operator_email, expires_at, status, revoked_at, \
                  revoke_reason) \
              VALUES (sha256(gen_random_uuid()::text::bytea), 'operator@example.test', \
                  to_timestamp($1::bigint / 1000.0) + interval '1 year', 1, \
                  to_timestamp($1::bigint / 1000.0), $2) RETURNING id::text",
        count: "SELECT count(operator_email) FROM license.license WHERE id = $1::text::uuid",
        ms: Some(30 * DAY_MS),
    },
    // What is in use stays, however old it is.
    Kept {
        what: "an account",
        add: "INSERT INTO account.account (email, password_hash, display_name, created_at) \
              VALUES (gen_random_uuid() || '@example.test', 'none', left($2, 32), \
                  to_timestamp($1::bigint / 1000.0) - interval '1 year') RETURNING id::text",
        count: "SELECT count(*) FROM account.account WHERE id = $1::text::uuid",
        ms: None,
    },
    Kept {
        what: "a mail that waits",
        add: "INSERT INTO account.mail_job (to_address, template, payload, created_at, next_attempt_at) \
              SELECT 'waits@example.test', $2, '{}', to_timestamp($1::bigint / 1000.0), \
                  'infinity' RETURNING id::text",
        count: "SELECT count(*) FROM account.mail_job WHERE id = $1::text::uuid",
        ms: None,
    },
    Kept {
        what: "a server on the list, and its network",
        add: "WITH l AS (INSERT INTO license.license (key_hash, operator_email, expires_at) \
                  VALUES (sha256(gen_random_uuid()::text::bytea), 'operator@example.test', \
                      to_timestamp($1::bigint / 1000.0) + interval '1 year') RETURNING id) \
              INSERT INTO listing.server (id, public_key, name, address, region, protocol_version, \
                  info_digest, last_heartbeat_at, observed_ip) \
              SELECT id, '\\x00', $2, 'a:1', 'eu', 1, '\\x00', to_timestamp($1::bigint / 1000.0), \
                  '198.51.100.0' FROM l RETURNING id::text",
        count: "SELECT count(observed_ip) FROM listing.server WHERE id = $1::text::uuid",
        ms: None,
    },
    Kept {
        what: "the operator of a license in use",
        add: "INSERT INTO license.license (key_hash, operator_email, expires_at, revoke_reason) \
              VALUES (sha256(gen_random_uuid()::text::bytea), 'operator@example.test', \
                  to_timestamp($1::bigint / 1000.0) + interval '1 year', $2) RETURNING id::text",
        count: "SELECT count(operator_email) FROM license.license WHERE id = $1::text::uuid",
        ms: None,
    },
    Kept {
        what: "a report about a server",
        add: "WITH l AS (INSERT INTO license.license (key_hash, operator_email, expires_at) \
                  VALUES (sha256(gen_random_uuid()::text::bytea), 'operator@example.test', \
                      to_timestamp($1::bigint / 1000.0) + interval '1 year') RETURNING id), \
              s AS (INSERT INTO listing.server (id, public_key, name, address, region, \
                  protocol_version, info_digest, listed) \
                  SELECT id, '\\x00', 'reported', 'a:1', 'eu', 1, '\\x00', false FROM l \
                  RETURNING id) \
              INSERT INTO listing.server_report (server_id, reporter_account_id, category, text, \
                  created_at) \
              SELECT id, $2::text::uuid, 'other', '', to_timestamp($1::bigint / 1000.0) FROM s \
              RETURNING id::text",
        count: "SELECT count(*) FROM listing.server_report WHERE id = $1::text::uuid",
        ms: Some(90 * DAY_MS),
    },
];

#[tokio::test]
async fn each_row_goes_at_its_time_and_not_before() {
    let Some(it) = Setup::new("boundaries").await else {
        return;
    };
    let account = it.insert(ROWS[8].add, "retention").await;
    let mut ids = Vec::new();
    for row in &ROWS {
        ids.push(it.insert(row.add, &account).await);
    }
    // A minute before the end of each, and at its end.
    let mut times: Vec<i64> = ROWS.iter().filter_map(|row| row.ms).collect();
    times.sort_unstable();
    times.dedup();
    for at in times.iter().flat_map(|end| [end - MINUTE_MS, *end]) {
        it.pass_at(at).await;
        for (row, id) in ROWS.iter().zip(&ids) {
            let expected = i64::from(row.ms.is_none_or(|end| at < end));
            assert_eq!(
                it.count(row.count, id).await,
                expected,
                "{} at {at}",
                row.what
            );
        }
    }
}

#[tokio::test]
async fn a_deleted_account_is_gone_after_thirty_days() {
    let Some(it) = Setup::new("deletion").await else {
        return;
    };
    // The mail to the new account is due for the tests of the outbox, until the account is gone.
    let _alone = crate::mail::tests::OUTBOX.lock().await;
    let email = it
        .insert(
            "SELECT gen_random_uuid() || $2 || left($1::bigint::text, 0)",
            "@example.test",
        )
        .await;
    let body = json!({"email": email, "password": PASSWORD, "display_name": "Player"});
    let (status, _) = it.send("POST", "/v1/accounts", "", &body).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let id = it
        .insert(
            "UPDATE account.account SET email_verified_at = to_timestamp($1::bigint / 1000.0) \
             WHERE email = $2::text::citext RETURNING id::text",
            &email,
        )
        .await;
    let login = json!({"email": email, "password": PASSWORD});
    let (status, tokens) = it.send("POST", "/v1/sessions", "", &login).await;
    assert_eq!(status, StatusCode::OK);
    let access = tokens["access_token"].as_str().expect("a token");

    let nobody = it.send("DELETE", "/v1/account", "", &json!({})).await;
    assert_eq!(nobody.0, StatusCode::UNAUTHORIZED);
    // Twice: the thirty days do not start again.
    let until = (NOW_MS + 30 * DAY_MS) / 1000;
    for _ in 0..2 {
        let deleted = it.send("DELETE", "/v1/account", access, &json!({})).await;
        assert_eq!(
            deleted,
            (StatusCode::OK, json!({"recoverable_until": until}))
        );
        it.clock.advance(1_000_000);
    }
    let (status, _) = it.send("POST", "/v1/sessions", "", &login).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let refresh = json!({"refresh_token": tokens["refresh_token"]});
    let (status, _) = it.send("POST", "/v1/sessions/refresh", "", &refresh).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    it.pass_at(29 * DAY_MS).await;
    let account = "SELECT count(*) FROM account.account WHERE id = $1::text::uuid";
    assert_eq!(it.count(account, &id).await, 1);
    // Children that are too young to go for their own age.
    for row in &ROWS[..5] {
        it.insert(row.add, &id).await;
    }
    it.insert(
        "INSERT INTO account.mail_job (to_address, template, payload, created_at, next_attempt_at) \
         SELECT email, 'verify_email', '{}', to_timestamp($1::bigint / 1000.0), 'infinity' \
         FROM account.account WHERE id = $2::text::uuid RETURNING id::text",
        &id,
    )
    .await;
    it.pass_at(30 * DAY_MS).await;
    assert_eq!(it.count(account, &id).await, 0);
    for table in [
        "account.email_verification",
        "account.password_reset",
        "session.session",
    ] {
        let sql = format!("SELECT count(*) FROM {table} WHERE account_id = $1::text::uuid");
        assert_eq!(it.count(&sql, &id).await, 0, "{table}");
    }
    let mails = "SELECT count(*) FROM account.mail_job WHERE to_address = $1::text::citext";
    assert_eq!(it.count(mails, &email).await, 0);
}

#[tokio::test]
async fn pass_is_logged_once() {
    let Some(it) = Setup::new("log").await else {
        return;
    };
    let account = it.insert(ROWS[8].add, "retention").await;
    for row in &ROWS {
        it.insert(row.add, &account).await;
    }
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    it.pass_at(40 * DAY_MS).await;
    let text = String::from_utf8(log.0.lock().expect("log").clone()).expect("text");
    assert_eq!(text.lines().count(), 1, "{text}");
    for field in [
        "accounts=",
        "mails=",
        "secrets=",
        "sessions=",
        "observed_ips=",
        "operators=",
        "server_reports=",
    ] {
        assert_eq!(text.matches(field).count(), 1, "{field}: {text}");
    }
    for personal in ["example.test", "198.51.100", account.as_str()] {
        assert!(!text.contains(personal), "{text}");
    }
}
