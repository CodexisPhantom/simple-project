//! These run against the server of `SIXM_TEST_DATABASE_URL`, and skip without it. Each has a database
//! of its own there: they end every session, and count what is in the tables.

use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::http::{Request, header};
use sixm_telemetry::clock::VirtualClock;
use sqlx_core::raw_sql::raw_sql;
use sqlx_postgres::PgPool;
use tower::ServiceExt;

use super::*;
use crate::app::build_router;
use crate::signing::SigningKeys;

const ADMIN: &str = "an-admin-token-of-more-than-32-characters";
pub(crate) const NOW_MS: i64 = 1_800_000_000_000;

/// Services with a new database.
pub(crate) struct Own {
    pub(crate) state: AppState,
    server: PgPool,
    name: String,
}

impl Own {
    pub(crate) async fn new(test: &str) -> Option<Self> {
        let Ok(url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
            eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping {test}");
            return None;
        };
        let server = PgPool::connect(&url).await.expect("test database");
        let name = format!("sixm_{test}_{}", std::process::id());
        for sql in ["DROP DATABASE IF EXISTS", "CREATE DATABASE"] {
            // The usual template is refused while another test copies it.
            let template = if sql.starts_with('C') {
                " TEMPLATE template0"
            } else {
                ""
            };
            let sql = format!("{sql} {name}{template}");
            raw_sql(&sql).execute(&server).await.expect("a database");
        }
        let (before, _) = url.rsplit_once('/').expect("the name of a database");
        let pool = PgPool::connect(&format!("{before}/{name}"))
            .await
            .expect("the new one");
        crate::db::migrate(&pool).await.expect("migrated");
        let clock = Arc::new(VirtualClock::new(0, NOW_MS));
        let state = AppState::new(pool, SigningKeys::empty(), clock);
        let state = state.with_admin_token(ADMIN).expect("long enough");
        Some(Self {
            state,
            server,
            name,
        })
    }

    pub(crate) async fn run(&self, sql: &'static str) {
        raw_sql(sql)
            .execute(&self.state.pool)
            .await
            .expect("it runs");
    }

    async fn count(&self, sql: &'static str) -> i64 {
        let row = query(sql).fetch_one(&self.state.pool).await.expect("a row");
        row.try_get(0).expect("a number")
    }

    async fn post(&self, path: &str, token: &str, body: &Value) -> (StatusCode, String) {
        let request = Request::post(path)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .expect("request");
        let app = build_router(self.state.clone());
        let response = app.oneshot(request).await.expect("response");
        let status = response.status();
        let body = to_bytes(response.into_body(), 1 << 20).await.expect("body");
        (status, String::from_utf8(body.to_vec()).expect("a text"))
    }

    pub(crate) async fn remove(self) {
        self.state.pool.close().await;
        let sql = format!("DROP DATABASE {} WITH (FORCE)", self.name);
        raw_sql(&sql).execute(&self.server).await.expect("dropped");
    }
}

/// Ann has everything that an account can have, and Bob has the same.
const TWO_PLAYERS: &str = "
DO $$
DECLARE who text; it uuid; lic uuid;
BEGIN
  FOREACH who IN ARRAY ARRAY['ann', 'bob'] LOOP
    INSERT INTO account.account (email, email_verified_at, password_hash, display_name)
      VALUES (who || '@example.test', now(), 'hash-of-' || who, 'I am ' || who) RETURNING id INTO it;
    INSERT INTO account.email_verification (account_id, secret_hash, expires_at)
      VALUES (it, ('code-of-' || who)::bytea, now());
    INSERT INTO session.session (chain_id, account_id, refresh_hash, expires_at, client_ip, user_agent)
      SELECT gen_random_uuid(), it, ('refresh-of-' || who || n)::bytea, now(), '198.51.100.0',
        'agent of ' || who FROM generate_series(1, 2) n;
    INSERT INTO account.mail_job (to_address, template, payload)
      VALUES (who || '@example.test', 'verify_email', jsonb_build_object('secret', 'secret-of-' || who));
    INSERT INTO license.license (key_hash, server_key, operator_email, expires_at)
      VALUES (('license-of-' || who)::bytea, ('server-of-' || who)::bytea, who || '@example.test', now())
      RETURNING id INTO lic;
    INSERT INTO listing.server (id, public_key, name, address, region, protocol_version, info_digest)
      VALUES (lic, '\\x00', 'Server of ' || who, 'a:1', 'eu', 1, '\\x00');
    INSERT INTO listing.server_report (server_id, reporter_account_id, category, text, created_at)
      VALUES (lic, it, 'other', 'says ' || who, now());
    INSERT INTO report.diagnostics (id, account_id, bytes, files, has_dump, created_at)
      VALUES (gen_random_uuid(), it, 1, 1, false, now());
  END LOOP;
END $$";

#[tokio::test]
async fn revoke_all_sessions() {
    let Some(it) = Own::new("revoke_all").await else {
        return;
    };
    it.run(TWO_PLAYERS).await;
    let path = "/v1/sessions/revoke-all";
    let live = "SELECT count(*) FROM session.session WHERE revoked_at IS NULL";
    let everybody = json!({"everybody": true});
    for (token, body, expected) in [
        ("another", &everybody, StatusCode::FORBIDDEN),
        (ADMIN, &json!({}), StatusCode::BAD_REQUEST),
        (ADMIN, &json!({"everybody": false}), StatusCode::OK),
        (
            ADMIN,
            &json!({"email": "carol@example.test"}),
            StatusCode::NOT_FOUND,
        ),
    ] {
        let (status, answer) = it.post(path, token, body).await;
        assert_eq!(status, expected, "{body}: {answer}");
        assert_eq!(it.count(live).await, 4);
    }
    let ann = json!({"email": "Ann@example.test"});
    let (_, answer) = it.post(path, ADMIN, &ann).await;
    assert_eq!(answer, r#"{"sessions":2}"#);
    let of_bob = "SELECT count(*) FROM session.session s JOIN account.account a ON a.id = account_id \
                  WHERE revoked_at IS NULL AND email = 'bob@example.test'";
    assert_eq!(it.count(of_bob).await, 2);
    let (_, answer) = it.post(path, ADMIN, &everybody).await;
    assert_eq!(answer, r#"{"sessions":2}"#);
    assert_eq!(it.count(live).await, 0);
    // The servers go on.
    let listed = "SELECT count(*) FROM listing.server s JOIN license.license l ON l.id = s.id \
                  WHERE listed AND status = 0";
    assert_eq!(it.count(listed).await, 2);
    it.remove().await;
}

/// A refresh that has begun adds one more session, and it must not live on.
#[tokio::test]
async fn everybody_includes_who_refreshes_right_now() {
    let Some(it) = Own::new("revoke_race").await else {
        return;
    };
    it.run(TWO_PLAYERS).await;
    let mut refresh = it.state.pool.begin().await.expect("a transaction");
    query("SELECT id FROM session.session LIMIT 1 FOR UPDATE")
        .execute(&mut *refresh)
        .await
        .expect("the used row");
    let state = it.state.clone();
    let everybody = tokio::spawn(async move { end_every_session(&state).await });
    // Until it waits for the lock.
    let waits = "SELECT count(*) FROM pg_locks WHERE NOT granted";
    while it.count(waits).await == 0 {
        tokio::task::yield_now().await;
    }
    query(
        "INSERT INTO session.session (chain_id, account_id, refresh_hash, expires_at) \
         SELECT gen_random_uuid(), id, 'the next one', now() FROM account.account LIMIT 1",
    )
    .execute(&mut *refresh)
    .await
    .expect("the next row");
    refresh.commit().await.expect("committed");
    assert_eq!(everybody.await.expect("no panic").expect("done"), 5);
    it.remove().await;
}

#[tokio::test]
async fn an_export_has_all_of_one_account_and_no_secret() {
    let Some(it) = Own::new("export").await else {
        return;
    };
    it.run(TWO_PLAYERS).await;
    let path = "/v1/account-exports";
    let ann = json!({"email": "ann@example.test"});
    let (status, _) = it.post(path, "another", &ann).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let nobody = json!({"email": "carol@example.test"});
    assert_eq!(it.post(path, ADMIN, &nobody).await.0, StatusCode::NOT_FOUND);

    let (status, text) = it.post(path, ADMIN, &ann).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let data: Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(data["account"]["display_name"], "I am ann");
    for (list, length) in [
        ("sessions", 2),
        ("mails", 1),
        ("licenses", 1),
        ("server_reports", 1),
        ("diagnostics", 1),
    ] {
        assert_eq!(data[list].as_array().map(Vec::len), Some(length), "{list}");
    }
    assert_eq!(data["licenses"][0]["name"], "Server of ann");
    assert_eq!(data["server_reports"][0]["text"], "says ann");
    assert_eq!(data["sessions"][0]["user_agent"], "agent of ann");
    let text = text.to_lowercase();
    assert!(!text.contains("bob"), "{text}");
    for secret in [
        "hash",
        "code-of",
        "refresh",
        "secret",
        "license-of",
        "server-of",
        "\\\\x",
    ] {
        assert!(!text.contains(secret), "{secret}: {text}");
    }

    // Whoever has not shown that the address is theirs gets no license of it.
    it.run("UPDATE account.account SET email_verified_at = NULL")
        .await;
    let (_, text) = it.post(path, ADMIN, &ann).await;
    let data: Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(data["licenses"], json!([]));
    it.remove().await;
}

/// The export names its columns, so each new one has to be looked at by somebody.
#[tokio::test]
async fn every_column_was_thought_of() {
    let Some(it) = Own::new("columns").await else {
        return;
    };
    let columns = "SELECT count(*) FROM information_schema.columns \
                   WHERE table_schema IN ('account', 'session', 'license', 'listing', 'report')";
    assert_eq!(
        it.count(columns).await,
        84,
        "is the new column part of an export, and of docs/legal/privacy.md? Then change the number"
    );
    it.remove().await;
}
