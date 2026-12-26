//! Most of these run against the database of `SIXM_TEST_DATABASE_URL`, and skip without it.

use axum::body::{Body, to_bytes};
use axum::http::Request;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sixm_security::listing::{Heartbeat, Registration, ServerStatus};
use sixm_security::{SessionClaims, Validity};
use tower::ServiceExt;

use super::*;
use crate::app::build_router;
use crate::listing::tests::Setup;

const ADMIN: &str = "an-admin-token-of-more-than-32-characters";
/// So late that no retention pass and no sweep of another test comes near.
const DAY: i64 = 8000;

struct Answered {
    status: StatusCode,
    body: Vec<u8>,
}

impl Answered {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("JSON")
    }
}

/// The services with one server on the list, under a name that nobody else has.
struct List {
    it: Setup,
    name: String,
    server_key: String,
}

impl List {
    async fn new(test: &str) -> Option<Self> {
        let mut it = Setup::new(test, DAY).await?;
        it.state = it.state.with_admin_token(ADMIN).expect("long enough");
        let list = Self {
            name: format!("Server {:032x}", it.id),
            server_key: URL_SAFE_NO_PAD.encode(it.key.public_key().as_bytes()),
            it,
        };
        assert_eq!(list.register(1, &list.name).await, StatusCode::OK);
        Some(list)
    }

    async fn register(&self, sequence: u64, name: &str) -> StatusCode {
        let registration = Registration {
            name: name.to_owned(),
            ..self.it.registration(sequence)
        };
        self.it.post("", &registration).await.0
    }

    async fn heartbeat(&self, sequence: u64, change: impl FnOnce(&mut ServerStatus)) -> Answered {
        let mut heartbeat: Heartbeat = self.it.heartbeat(sequence);
        change(&mut heartbeat.status);
        let (status, body) = self.it.post("heartbeat", &heartbeat).await;
        Answered { status, body }
    }

    async fn send(&self, method: &str, path: &str, bearer: &str, body: &Value) -> Answered {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {bearer}"))
            .body(Body::from(body.to_string()))
            .expect("request");
        let app = build_router(self.it.state.clone());
        let response = app.oneshot(request).await.expect("response");
        let status = response.status();
        let body = to_bytes(response.into_body(), 64 * 1024).await;
        let body = body.expect("body").to_vec();
        Answered { status, body }
    }

    /// An account that is logged in, and its token.
    async fn player(&self, is_verified: bool) -> (String, String) {
        let now_ms = self.it.state.clock.unix_ms();
        let row = query(
            "WITH a AS (INSERT INTO account.account \
                     (email, password_hash, display_name, email_verified_at) \
                 VALUES (gen_random_uuid() || '@example.test', 'none', 'Reporter', \
                     CASE WHEN $1 THEN now() END) RETURNING id) \
             INSERT INTO session.session (chain_id, account_id, refresh_hash, expires_at) \
             SELECT gen_random_uuid(), id, sha256(gen_random_uuid()::text::bytea), \
                 to_timestamp($2::bigint / 1000.0) + interval '30 days' FROM a \
             RETURNING account_id::text AS account, chain_id::text AS chain",
        )
        .bind(is_verified)
        .bind(now_ms)
        .fetch_one(&self.it.state.pool)
        .await
        .expect("an account");
        let account: String = row.try_get("account").expect("an id");
        let (kid, key) = self.it.state.keys.newest().expect("a key");
        let issued_at = unix_secs(now_ms);
        let claims = SessionClaims {
            kid,
            validity: Validity {
                issued_at,
                expires_at: issued_at + 900,
            },
            account: uuid_number(&account).expect("an id"),
            session: uuid_number(row.try_get("chain").expect("an id")).expect("an id"),
        };
        (account, URL_SAFE_NO_PAD.encode(claims.encode(&key)))
    }

    async fn report(&self, token: &str) -> Answered {
        let body = json!({
            "server_key": self.server_key,
            "category": "impersonation",
            "text": "it says \"official\",\nand is not",
        });
        self.send("POST", "/v1/server-reports", token, &body).await
    }

    async fn decide(&self, token: &str, decision: &str) -> StatusCode {
        // A decision is about the reports before it.
        self.it.clock.advance(1_000_000);
        let path = format!("/v1/servers/{:032x}/moderation", self.it.id);
        let body = json!({ "decision": decision });
        let answered = self.send("POST", &path, token, &body).await;
        self.it.clock.advance(1_000_000);
        answered.status
    }

    /// The reports about this server that an administrator still has to look at.
    async fn open(&self) -> Vec<Value> {
        let answered = self
            .send("GET", "/v1/server-reports", ADMIN, &Value::Null)
            .await;
        assert_eq!(answered.status, StatusCode::OK);
        let reports = answered.json()["reports"].take();
        let reports: Vec<Value> = serde_json::from_value(reports).expect("a list");
        let ours = reports.into_iter().filter(|it| it["name"] == *self.name);
        ours.collect()
    }

    /// Whether players see it. Everything they can read is put into `seen`.
    async fn is_shown(&self, seen: &mut Vec<u8>) -> bool {
        let page = format!(
            "/v1/servers?format=json&name={}",
            self.name.replace(' ', "%20")
        );
        let page = self.send("GET", &page, "", &Value::Null).await;
        assert_eq!(page.status, StatusCode::OK);
        let detail = format!("/v1/servers/{}?format=json", self.server_key);
        let detail = self.send("GET", &detail, "", &Value::Null).await;
        let count = page.json()["servers"].as_array().expect("a list").len();
        seen.extend(page.body);
        seen.extend(detail.body);
        match (count, detail.status) {
            (1, StatusCode::OK) => true,
            (0, StatusCode::NOT_FOUND) => false,
            other => panic!("page and detail disagree: {other:?}"),
        }
    }
}

#[tokio::test]
async fn the_fifth_player_hides_a_server_until_an_administrator_decides() {
    let Some(list) = List::new("moderation").await else {
        return;
    };
    let mut seen = Vec::new();
    let mut players = Vec::new();
    for _ in 0..5 {
        players.push(list.player(true).await);
    }
    // The first one twice: that is still one player.
    let (_, first) = &players[0];
    assert_eq!(list.report(first).await.status, StatusCode::NO_CONTENT);
    for (_, token) in &players[..4] {
        assert_eq!(list.report(token).await.status, StatusCode::NO_CONTENT);
    }
    assert!(list.is_shown(&mut seen).await, "four players");
    assert_eq!(
        list.report(&players[4].1).await.status,
        StatusCode::NO_CONTENT
    );
    assert!(!list.is_shown(&mut seen).await, "five players");

    // Nothing the server sends brings it back.
    let beat = list.heartbeat(2, |_| {}).await;
    assert_eq!(beat.status, StatusCode::OK);
    seen.extend(beat.body);
    assert_eq!(list.register(3, "Another name").await, StatusCode::OK);
    assert_eq!(list.register(4, &list.name).await, StatusCode::OK);
    assert!(!list.is_shown(&mut seen).await);

    let open = list.open().await;
    assert_eq!(open.len(), 6);
    assert_eq!(open[0]["is_hidden"], true);
    // They all came at the same time here, so any of them may be the first.
    assert!(players.iter().any(|(id, _)| open[0]["reporter"] == **id));
    assert_eq!(open[0]["server_id"].as_str().map(str::len), Some(36));
    for token in ["", first] {
        let refused = list
            .send("GET", "/v1/server-reports", token, &Value::Null)
            .await;
        assert!(refused.status.is_client_error());
        assert!(list.decide(token, "clear").await.is_client_error());
    }

    // What was decided is done: one more report does not hide it again.
    assert_eq!(list.decide(ADMIN, "clear").await, StatusCode::NO_CONTENT);
    assert!(list.is_shown(&mut seen).await);
    assert!(list.open().await.is_empty());
    assert_eq!(list.report(first).await.status, StatusCode::NO_CONTENT);
    assert!(list.is_shown(&mut seen).await);
    assert_eq!(list.open().await.len(), 1);

    assert_eq!(list.decide(ADMIN, "delist").await, StatusCode::NO_CONTENT);
    assert_eq!(list.heartbeat(5, |_| {}).await.status, StatusCode::OK);
    assert!(!list.is_shown(&mut seen).await);
    assert_eq!(list.decide(ADMIN, "clear").await, StatusCode::NO_CONTENT);
    assert!(list.is_shown(&mut seen).await);

    // Neither a player nor the operator learns who it was, or what was said.
    let seen = String::from_utf8_lossy(&seen);
    assert!(!seen.contains("and is not"));
    for (account, _) in &players {
        assert!(!seen.contains(account.as_str()));
        assert!(!seen.contains(&account.replace('-', "")));
    }
}

#[tokio::test]
async fn reports_from_last_week_do_not_count() {
    let Some(list) = List::new("moderation_window").await else {
        return;
    };
    for _ in 0..4 {
        let (_, token) = list.player(true).await;
        assert_eq!(list.report(&token).await.status, StatusCode::NO_CONTENT);
    }
    list.it.clock.advance((WINDOW_MS + 1000) * 1000);
    let (_, token) = list.player(true).await;
    assert_eq!(list.report(&token).await.status, StatusCode::NO_CONTENT);
    let row = query("SELECT moderation FROM listing.server WHERE id = $1::text::uuid")
        .bind(format!("{:032x}", list.it.id))
        .fetch_one(&list.it.state.pool)
        .await
        .expect("a row");
    assert_eq!(row.try_get::<i16, _>("moderation").expect("a number"), OK);
}

#[tokio::test]
async fn who_may_report_and_how_often() {
    let Some(list) = List::new("moderation_limits").await else {
        return;
    };
    assert_eq!(list.report("").await.status, StatusCode::UNAUTHORIZED);
    let (_, unverified) = list.player(false).await;
    assert_eq!(list.report(&unverified).await.status, StatusCode::FORBIDDEN);

    let (account, token) = list.player(true).await;
    let long = "x".repeat(MAX_TEXT_BYTES + 1);
    let bad = json!({"server_key": "none", "category": "boring", "text": long});
    let refused = list.send("POST", "/v1/server-reports", &token, &bad).await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        refused.json()["fields"],
        json!(["server_key", "category", "text"])
    );
    let nobody = sixm_security::SigningKey::from_seed(&[0x33; 32]).public_key();
    let unknown = json!({
        "server_key": URL_SAFE_NO_PAD.encode(nobody.as_bytes()),
        "category": "other",
    });
    let refused = list
        .send("POST", "/v1/server-reports", &token, &unknown)
        .await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND);
    for _ in 0..3 {
        assert_eq!(list.report(&token).await.status, StatusCode::NO_CONTENT);
    }
    assert_eq!(
        list.report(&token).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );

    // A token is good for some minutes more, the account is not.
    let (gone, token) = list.player(true).await;
    query("UPDATE account.account SET disabled_at = now() WHERE id = $1::text::uuid")
        .bind(&gone)
        .execute(&list.it.state.pool)
        .await
        .expect("disabled");
    assert_eq!(list.report(&token).await.status, StatusCode::UNAUTHORIZED);
    assert_ne!(gone, account);
}

#[tokio::test]
async fn a_name_that_passes_for_ours_is_refused() {
    let Some(list) = List::new("moderation_names").await else {
        return;
    };
    for name in ["SixM", "S1XM - 0fficial!", "Official"] {
        let status = list.register(2, name).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{name}");
    }
    let tagged = |status: &mut ServerStatus| status.tags = vec!["OFFICIAL".to_owned()];
    let refused = list.heartbeat(2, tagged).await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused.json()["error"], "reserved_name");
    assert_eq!(list.register(2, "two\nlines").await, refused.status);
    assert_eq!(list.register(2, "Paris RP on SixM").await, StatusCode::OK);
}

#[tokio::test]
async fn over_cap_count_is_bounded() {
    let Some(list) = List::new("moderation_counts").await else {
        return;
    };
    let players = |count| move |status: &mut ServerStatus| status.players_online = count;
    let implausible = || list.it.state.metrics.implausible_counts.get();
    assert_eq!(list.heartbeat(2, players(0)).await.status, StatusCode::OK);
    assert_eq!(implausible(), 0);
    assert_eq!(list.heartbeat(3, players(64)).await.status, StatusCode::OK);
    assert_eq!(implausible(), 1);
    assert_eq!(list.heartbeat(4, players(64)).await.status, StatusCode::OK);
    assert_eq!(implausible(), 1, "it was full before");
    let over = list.heartbeat(5, players(65)).await;
    assert_eq!(over.json()["fields"], json!(["players_online"]));
}

#[test]
fn a_rise_counts_against_the_size_of_the_server() {
    for (before, now, most, expected) in [
        (0, 8, 8, false),
        (0, 32, 64, true),
        (0, 31, 32, false),
        (100, 140, 1000, false),
        (100, 600, 1000, true),
        (600, 0, 1000, false),
    ] {
        assert_eq!(
            is_implausible(before, now, most),
            expected,
            "{before} to {now} of {most}"
        );
    }
}

#[test]
fn the_reserved_names_are_written_the_way_they_are_compared() {
    for name in RESERVED_NAMES {
        assert_eq!(folded(name), name);
    }
}

/// The config of the Linux package has the defaults of the server, which a test there makes sure of.
#[test]
fn a_server_that_was_given_no_name_is_not_refused_for_it() {
    let config = include_str!("../../../../../ops/linux/server.toml");
    let config: toml::Table = toml::from_str(config).expect("the config");
    let name = config["server"]["name"].as_str().expect("a name");
    assert!(!RESERVED_NAMES.contains(&folded(name).as_str()), "{name}");
}
