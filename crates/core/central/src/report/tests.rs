//! Most of these run against the database of `SIXM_TEST_DATABASE_URL`, and skip without it.

use std::collections::VecDeque;
use std::io::Cursor;
use std::task::{Context, Poll};

use axum::body::to_bytes;
use axum::http::Request;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sixm_security::{KeyPurpose, SessionClaims, Validity};
use sixm_telemetry::clock::VirtualClock;
use tower::ServiceExt;
use zeroize::Zeroizing;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use super::*;
use crate::app::build_router;
use crate::config::{Config, SigningKeyEntry};
use crate::mail::tests::Log;
use crate::rate_limit::Limiter;
use crate::session::unix_secs;

const ADMIN: &str = "an-admin-token-of-more-than-32-characters";
const NOW_MS: i64 = 1_200_000_000_000;
/// Whoever deletes old reports deletes those of the other tests too.
static REPORTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

struct Setup {
    state: AppState,
    clock: Arc<VirtualClock>,
    folder: PathBuf,
    account: String,
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

impl Setup {
    async fn new(test: &str) -> Option<Self> {
        let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
            eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping {test}");
            return None;
        };
        let folder = format!("sixm-reports-{test}-{}", std::process::id());
        let folder = std::env::temp_dir().join(folder);
        let config = Config {
            database_url,
            pool_size: 2,
            signing_keys: vec![SigningKeyEntry {
                kid: 1,
                secret: Zeroizing::new([0x11; 32]),
            }],
            reports_dir: Some(folder.clone()),
            ..Config::default()
        };
        let state = AppState::connect(&config).await.expect("test database");
        let mut state = state.with_admin_token(ADMIN).expect("long enough");
        let clock = Arc::new(VirtualClock::new(0, NOW_MS));
        state.clock = clock.clone();
        state.limiter = Limiter::new(clock.clone());
        let row = query(
            "INSERT INTO account.account (email, password_hash, display_name) \
             VALUES (gen_random_uuid() || '@example.test', 'none', 'Report') RETURNING id::text",
        )
        .fetch_one(&state.pool)
        .await
        .expect("an account");
        Some(Self {
            state,
            clock,
            folder,
            account: row.try_get("id").expect("id"),
        })
    }

    /// An access token of the account.
    fn token(&self) -> String {
        let (kid, key) = self.state.keys.newest(KeyPurpose::Auth).expect("a key");
        let issued_at = unix_secs(self.state.clock.unix_ms());
        let claims = SessionClaims {
            kid,
            validity: Validity {
                issued_at,
                expires_at: issued_at + 900,
            },
            account: uuid_number(&self.account).expect("an id"),
            session: 7,
        };
        URL_SAFE_NO_PAD.encode(claims.encode(&key))
    }

    async fn send(&self, request: Request<Body>) -> (StatusCode, Vec<u8>, HeaderMap) {
        let app = build_router(self.state.clone());
        let response = app.oneshot(request).await.expect("response");
        let (parts, body) = response.into_parts();
        let body = to_bytes(body, 1024 * 1024).await.expect("body");
        (parts.status, body.to_vec(), parts.headers)
    }

    async fn upload(&self, body: impl Into<Body>) -> (StatusCode, Value) {
        let request = Request::post("/v1/reports/diagnostics")
            .header("authorization", format!("Bearer {}", self.token()))
            .body(body.into())
            .expect("request");
        let (status, body, _) = self.send(request).await;
        (status, serde_json::from_slice(&body).expect("JSON"))
    }

    async fn fetch(&self, id: &str, token: Option<&str>) -> (StatusCode, Vec<u8>) {
        let mut request = Request::get(format!("/v1/reports/diagnostics/{id}"));
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        let request = request.body(Body::empty()).expect("request");
        let (status, body, _) = self.send(request).await;
        (status, body)
    }

    fn files(&self) -> Vec<String> {
        let files = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        files
            .map(|file| file.file_name().to_string_lossy().into_owned())
            .collect()
    }

    /// Bytes, files and whether there is a dump, for each report of the account.
    async fn rows(&self) -> Vec<(i64, i32, bool)> {
        let rows = query(
            "SELECT bytes, files, has_dump FROM report.diagnostics WHERE account_id = $1::text::uuid",
        )
        .bind(&self.account)
        .fetch_all(&self.state.pool)
        .await
        .expect("rows");
        let row = |row: &sqlx_postgres::PgRow| (row.get(0), row.get(1), row.get(2));
        rows.iter().map(row).collect()
    }
}

fn zipped(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in files {
        zip.start_file(*name, SimpleFileOptions::default())
            .expect("a file");
        zip.write_all(bytes).expect("written");
    }
    zip.finish().expect("a zip").into_inner()
}

const MANIFEST: (&str, &[u8]) = ("manifest.txt", b"SixM diagnostics report\n");

/// A body that comes in pieces and does not say how long it is.
struct Pieces(VecDeque<std::result::Result<Bytes, io::Error>>);

impl HttpBody for Pieces {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<std::result::Result<http_body::Frame<Bytes>, io::Error>>> {
        Poll::Ready(self.0.pop_front().map(|it| it.map(http_body::Frame::data)))
    }
}

#[tokio::test]
async fn a_report_is_kept_and_only_an_administrator_reads_it() {
    let Some(it) = Setup::new("kept").await else {
        return;
    };
    let _alone = REPORTS.lock().await;
    let zip = zipped(&[
        MANIFEST,
        ("logs/client/a.log", b"token=<redacted>\n"),
        // Nobody can look into a dump.
        ("dumps/crash.dmp", b"token=abc"),
    ]);
    let (status, answer) = it.upload(zip.clone()).await;
    assert_eq!(status, StatusCode::CREATED);
    let id = answer["report_id"].as_str().expect("an id").to_owned();
    assert_eq!(it.files(), [format!("{id}.zip")]);
    assert_eq!(it.rows().await, [(zip.len() as i64, 3, true)]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let facts = fs::metadata(file_of(&it.folder, &id)).expect("the file");
        assert_eq!(facts.permissions().mode() & 0o777, 0o600);
    }

    assert_eq!(it.fetch(&id, Some(ADMIN)).await, (StatusCode::OK, zip));
    assert_eq!(it.fetch(&id, None).await.0, StatusCode::UNAUTHORIZED);
    let own = it.fetch(&id, Some(&it.token())).await;
    assert_eq!(own.0, StatusCode::FORBIDDEN);
    for unknown in ["0123", "..%2Fx", "00000000-0000-4000-8000-000000000000"] {
        let (status, _) = it.fetch(unknown, Some(ADMIN)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{unknown}");
    }

    // It goes thirty days later, the file with the row.
    for (days, left) in [(29, 1), (30, 0)] {
        let before = NOW_MS + (days - 30) * DAY_MS;
        forget(&it.state, before).await.expect("a pass");
        assert_eq!((it.files().len(), it.rows().await.len()), (left, left));
    }
}

#[tokio::test]
async fn reject_path_stores_nothing() {
    let Some(it) = Setup::new("refused").await else {
        return;
    };
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let part = Bytes::from(vec![0; 1024 * 1024]);
    let endless = Pieces((0..101).map(|_| Ok(part.clone())).collect());
    let whole = zipped(&[MANIFEST]);
    let half = Bytes::copy_from_slice(&whole[..whole.len() / 2]);
    let cut = Pieces([Ok(half), Err(io::ErrorKind::ConnectionReset.into())].into());
    let secret = zipped(&[
        MANIFEST,
        ("logs/launcher.log", b"ok\r\ntoken=hunter2secret\r\n"),
    ]);
    // A megabyte of zeros takes about a kilobyte.
    let bomb = zipped(&[MANIFEST, ("a.txt", &vec![0; MAX_TEXT_BYTES as usize + 1])]);
    let many: Vec<_> = (0..MAX_ENTRIES).map(|n| format!("{n}.txt")).collect();
    let mut many: Vec<(&str, &[u8])> = many.iter().map(|it| (it.as_str(), &b""[..])).collect();
    many.push(MANIFEST);
    for (body, status, reason) in [
        (Body::new(endless), 413, "over_100_mb"),
        (Body::new(cut), 400, "incomplete"),
        (secret.into(), 422, "token_in_report"),
        (bomb.into(), 422, "not_a_report"),
        (zipped(&many).into(), 422, "not_a_report"),
        (zipped(&[("a.txt", b"")]).into(), 422, "not_a_report"),
        (Body::from("no zip"), 422, "not_a_report"),
        (Body::empty(), 422, "not_a_report"),
    ] {
        let (found, answer) = it.upload(body).await;
        assert_eq!(
            (found.as_u16(), answer),
            (status, json!({ "error": reason }))
        );
        assert_eq!(it.files(), [""; 0], "{reason}");
        // An hour later there are five more.
        it.clock.advance(12 * 60 * 1_000_000);
        it.clock.advance(3 * 60 * 60 * 1_000_000);
    }
    // One that says that it is too large is not even read.
    let request = Request::post("/v1/reports/diagnostics")
        .header("authorization", format!("Bearer {}", it.token()))
        .header("content-length", MAX_BYTES + 1)
        .body(Body::empty())
        .expect("request");
    assert_eq!(it.send(request).await.0, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(it.rows().await.is_empty());

    let request = Request::post("/v1/reports/diagnostics").body(whole.clone().into());
    let (status, ..) = it.send(request.expect("request")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let mut off = it.state.clone();
    off.reports_dir = None;
    let request = Request::post("/v1/reports/diagnostics").body(Body::from(whole));
    let refused = receive(&off, &it.account, request.expect("request")).await;
    assert!(matches!(refused, Err(Refusal::Off)));

    let text = String::from_utf8(log.0.lock().expect("log").clone()).expect("text");
    assert_eq!(text.matches("report_refused").count(), 9, "{text}");
    assert!(!text.contains("hunter2secret") && !text.contains("launcher.log"));
}

#[tokio::test]
async fn an_account_has_limits() {
    let Some(it) = Setup::new("limits").await else {
        return;
    };
    let _alone = REPORTS.lock().await;
    let zip = zipped(&[MANIFEST]);
    for _ in 0..5 {
        assert_eq!(it.upload(zip.clone()).await.0, StatusCode::CREATED);
    }
    let request = Request::post("/v1/reports/diagnostics")
        .header("authorization", format!("Bearer {}", it.token()))
        .body(zip.clone().into())
        .expect("request");
    let (status, _, headers) = it.send(request).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(headers.contains_key("retry-after"));

    // Full, but for the last one that still fits.
    it.clock.advance(24 * 60 * 60 * 1_000_000);
    let room = async |bytes: i64| {
        query(
            "UPDATE report.diagnostics SET bytes = CASE WHEN id = (SELECT min(id::text)::uuid \
                 FROM report.diagnostics WHERE account_id = $1::text::uuid) THEN $2 ELSE 0 END \
             WHERE account_id = $1::text::uuid",
        )
        .bind(&it.account)
        .bind(MAX_STORED_BYTES - bytes)
        .execute(&it.state.pool)
        .await
        .expect("changed");
    };
    let size = zip.len() as i64;
    let full = (StatusCode::CONFLICT, json!({"error": "over_500_mb_stored"}));
    room(size - 1).await;
    assert_eq!(it.upload(zip.clone()).await, full);
    assert_eq!(it.files().len(), 5);
    room(size).await;
    // Two at the same time take the room of one.
    let (a, b) = tokio::join!(it.upload(zip.clone()), it.upload(zip.clone()));
    let mut both = [a.0, b.0];
    both.sort();
    assert_eq!(both, [StatusCode::CREATED, StatusCode::CONFLICT]);
    assert_eq!(it.files().len(), 6);

    // Whoever deleted the account sends no more.
    it.clock.advance(24 * 60 * 60 * 1_000_000);
    query("UPDATE account.account SET disabled_at = now() WHERE id = $1::text::uuid")
        .bind(&it.account)
        .execute(&it.state.pool)
        .await
        .expect("disabled");
    room(size).await;
    assert_eq!(it.upload(zip).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(it.files().len(), 6);
    forget(&it.state, it.state.clock.unix_ms())
        .await
        .expect("a pass");
}

#[test]
fn an_upload_that_was_killed_is_cleared() {
    let folder = std::env::temp_dir().join(format!("sixm-reports-killed-{}", std::process::id()));
    let (part, _) = Part::create(&folder, "one").expect("a file");
    std::mem::forget(part);
    fs::write(folder.join("two.zip"), "").expect("written");
    clear_unfinished(&folder);
    assert!(!folder.join("one.part").exists() && folder.join("two.zip").exists());
    fs::remove_dir_all(folder).expect("removed");
}

#[test]
fn each_credential_is_found_and_what_the_launcher_left_is_not() {
    for (line, kind) in [
        ("token=abc", "token"),
        ("  password : x", "password"),
        (r#"{"license_key": "a"}"#, "license_key"),
        ("X-License-Key: a", "license_key"),
        ("a='1' accessToken='2'", "token"),
        ("got Bearer abcdefghijklmnopqrstuv", "bearer_token"),
    ] {
        let found = credential(line).unwrap_or("nothing");
        assert_eq!(found, format!("{kind}_in_report"), "{line}");
    }
    for line in [
        "token=<redacted>",
        "Password = <redacted>",
        r#"{"session_token": "<redacted>", "port": 1}"#,
        "Authorization: <redacted>",
        "tokens spent: many; token",
        "the bearer token is missing",
        "token:",
        "",
    ] {
        assert_eq!(credential(line), None, "{line}");
    }
}
