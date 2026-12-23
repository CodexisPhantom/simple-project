//! Diagnostics reports that players send on purpose (services.md §8.1).
//!
//! An upload goes to a file that is not a report yet, and becomes one only when it is whole, is a
//! report of the launcher, and shows no credential. Whatever ends it before that takes the file with
//! it. Only an administrator reads a report, and the retention pass deletes it after 30 days.

use std::fs::{self, File};
use std::future::poll_fn;
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes, HttpBody};
use axum::extract::{Path as UrlPath, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{from_fn_with_state, map_response};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use serde::Serialize;
use sqlx_core::query::query;
use sqlx_core::row::Row;
use tokio::sync::mpsc;
use zip::ZipArchive;

use crate::account::{internal_error, json_error, no_store};
use crate::app::AppState;
use crate::license::administrator;
use crate::rate_limit::{Limit, Limited};
use crate::session::{bearer, uuid_number};
use crate::{Error, Result};

/// The largest report: what the launcher puts in one before it is compressed.
const MAX_BYTES: u64 = 100 * 1024 * 1024;
/// What one account may have here at the same time.
const MAX_STORED_BYTES: i64 = 500 * 1024 * 1024;
/// Entries in a report. The launcher puts in some dozens.
const MAX_ENTRIES: usize = 1000;
/// The largest text in a report. The launcher cuts them at 16 MiB.
const MAX_TEXT_BYTES: u64 = 32 * 1024 * 1024;
/// All texts together: a small zip can hold very much.
const MAX_TEXTS_BYTES: u64 = 2 * MAX_BYTES;
/// How long an upload may stand still.
const MAX_PAUSE: Duration = Duration::from_secs(30);
/// What the launcher writes where a secret was.
const REDACTED: &str = "<redacted>";
/// Endings of what is not text: a dump, and a recording.
const DUMP: &str = ".dmp";
const RECORDING: &str = ".sixmrec";

pub(crate) fn router(state: &AppState) -> Router<AppState> {
    Router::new()
        .route("/v1/reports/diagnostics/{id}", get(fetch))
        .route_layer(from_fn_with_state(state.clone(), administrator))
        .route("/v1/reports/diagnostics", post(upload))
        .layer(map_response(no_store))
}

/// Why a report was not taken.
#[derive(Debug)]
enum Refusal {
    /// No good access token came with it.
    Token,
    /// These services keep no reports.
    Off,
    TooLarge,
    /// The account has too much here already.
    Full,
    /// It stopped before its end.
    Cut,
    /// It is not a zip with a `manifest.txt`, or not one the launcher would write.
    NotAReport,
    /// There is a credential in it, of this kind.
    Credential(&'static str),
    Limited(Limited),
    Failed(Error),
}

impl From<Limited> for Refusal {
    fn from(limited: Limited) -> Self {
        Self::Limited(limited)
    }
}

impl From<Error> for Refusal {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

impl From<sqlx_core::Error> for Refusal {
    fn from(error: sqlx_core::Error) -> Self {
        Self::Failed(error.into())
    }
}

impl From<io::Error> for Refusal {
    fn from(error: io::Error) -> Self {
        Self::Failed(Error::Io(error))
    }
}

impl Refusal {
    /// What the answer and the log say.
    fn reason(&self) -> &'static str {
        match self {
            Self::Token => "invalid_token",
            Self::Off => "reports_not_taken",
            Self::TooLarge => "over_100_mb",
            Self::Full => "over_500_mb_stored",
            Self::Cut => "incomplete",
            Self::NotAReport => "not_a_report",
            Self::Credential(kind) => kind,
            Self::Limited(_) => "rate_limited",
            Self::Failed(_) => "internal",
        }
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let status = match self {
            Self::Limited(limited) => return limited.into_response(),
            Self::Failed(error) => {
                tracing::error!(event = "report_error", error = %error, "report not kept");
                return internal_error();
            }
            Self::Token => StatusCode::UNAUTHORIZED,
            Self::Off => StatusCode::NOT_FOUND,
            Self::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            Self::Full => StatusCode::CONFLICT,
            Self::Cut => StatusCode::BAD_REQUEST,
            Self::NotAReport | Self::Credential(_) => StatusCode::UNPROCESSABLE_ENTITY,
        };
        json_error(status, self.reason())
    }
}

type Answer<T> = std::result::Result<T, Refusal>;

#[derive(Serialize)]
struct UploadResponse {
    /// For the player to name when they ask for help.
    report_id: String,
}

async fn upload(State(state): State<AppState>, request: Request) -> Response {
    let Some(claims) = bearer(&state, request.headers()) else {
        return Refusal::Token.into_response();
    };
    let account = format!("{:032x}", claims.account);
    match receive(&state, &account, request).await {
        Ok((report_id, bytes)) => {
            tracing::info!(event = "report_kept", account, bytes, report = %report_id, "report kept");
            (StatusCode::CREATED, Json(UploadResponse { report_id })).into_response()
        }
        Err(refusal) => {
            let reason = refusal.reason();
            tracing::warn!(event = "report_refused", account, reason, "report refused");
            refusal.into_response()
        }
    }
}

/// Returns the id of the report and its size.
async fn receive(state: &AppState, account: &str, request: Request) -> Answer<(String, u64)> {
    let folder = state.reports_dir.clone().ok_or(Refusal::Off)?;
    for limit in [Limit::ReportsHour, Limit::ReportsDay] {
        state.limiter.take(limit, account)?;
    }
    if announced(request.headers()).is_some_and(|bytes| bytes > MAX_BYTES) {
        return Err(Refusal::TooLarge);
    }
    // Asked again at the end. Here it saves the upload.
    let row = query(
        "SELECT gen_random_uuid()::text AS id, (SELECT coalesce(sum(bytes), 0)::bigint \
             FROM report.diagnostics WHERE account_id = $1::text::uuid) AS stored",
    )
    .bind(account)
    .fetch_one(&state.pool)
    .await?;
    if row.try_get::<i64, _>("stored")? >= MAX_STORED_BYTES {
        return Err(Refusal::Full);
    }
    let id: String = row.try_get("id")?;

    // One thread writes and then looks through it, while this task reads from the network.
    let (pieces, inbox) = mpsc::channel(4);
    let (to, name) = (Arc::clone(&folder), id.clone());
    let writer = tokio::task::spawn_blocking(move || write(&to, &name, inbox));
    let sent = send(request.into_body(), pieces).await;
    let written = writer.await.map_err(io::Error::other)?;
    sent?;
    let (part, bytes, found) = written?;

    keep(state, account, &id, bytes, &found).await?;
    let kept = part.finish(&file_of(&folder, &id));
    if let Err(error) = kept {
        query("DELETE FROM report.diagnostics WHERE id = $1::text::uuid")
            .bind(&id)
            .execute(&state.pool)
            .await?;
        return Err(error.into());
    }
    Ok((id, bytes))
}

fn announced(headers: &HeaderMap) -> Option<u64> {
    let length = headers.get(header::CONTENT_LENGTH)?;
    length.to_str().ok()?.parse().ok()
}

/// What the writer gets. Without an [`Piece::End`], the upload was cut.
enum Piece {
    Bytes(Bytes),
    End,
}

/// Hands the body over, piece by piece.
async fn send(mut body: Body, pieces: mpsc::Sender<Piece>) -> Answer<()> {
    let mut total = 0;
    loop {
        let frame = poll_fn(|context| Pin::new(&mut body).poll_frame(context));
        let frame = tokio::time::timeout(MAX_PAUSE, frame).await;
        let piece = match frame.map_err(|_| Refusal::Cut)? {
            None => Piece::End,
            Some(Err(_)) => return Err(Refusal::Cut),
            Some(Ok(frame)) => match frame.into_data() {
                Ok(bytes) => Piece::Bytes(bytes),
                Err(_) => continue,
            },
        };
        let is_end = matches!(piece, Piece::End);
        if let Piece::Bytes(bytes) = &piece {
            total += bytes.len() as u64;
            if total > MAX_BYTES {
                return Err(Refusal::TooLarge);
            }
        }
        // It only hangs up when it failed, and then it says why.
        if pieces.send(piece).await.is_err() || is_end {
            return Ok(());
        }
    }
}

/// A file that is not a report yet. It goes when this drops.
struct Part {
    path: PathBuf,
}

impl Drop for Part {
    fn drop(&mut self) {
        // Not there when it became a report.
        let _ = fs::remove_file(&self.path);
    }
}

impl Part {
    fn create(folder: &Path, id: &str) -> io::Result<(Self, File)> {
        fs::create_dir_all(folder)?;
        let path = folder.join(format!("{id}.part"));
        let mut options = File::options();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(&path)?;
        Ok((Self { path }, file))
    }

    fn finish(self, to: &Path) -> io::Result<()> {
        fs::rename(&self.path, to)
    }
}

fn file_of(folder: &Path, id: &str) -> PathBuf {
    folder.join(format!("{id}.zip"))
}

/// Writes the pieces to a file and looks through it when it is whole.
fn write(folder: &Path, id: &str, mut inbox: mpsc::Receiver<Piece>) -> Answer<(Part, u64, Found)> {
    let (part, mut file) = Part::create(folder, id)?;
    let mut total = 0;
    loop {
        match inbox.blocking_recv() {
            Some(Piece::Bytes(bytes)) => {
                file.write_all(&bytes)?;
                total += bytes.len() as u64;
            }
            Some(Piece::End) => break,
            None => return Err(Refusal::Cut),
        }
    }
    file.sync_all()?;
    let found = look_through(File::open(&part.path)?)?;
    Ok((part, total, found))
}

/// What a report has in it.
#[derive(Debug, PartialEq, Eq)]
struct Found {
    files: i32,
    has_dump: bool,
}

/// Refuses what is not a report, and one with a credential in a text.
fn look_through(file: File) -> Answer<Found> {
    let mut zip = ZipArchive::new(BufReader::new(file)).map_err(|_| Refusal::NotAReport)?;
    if zip.len() > MAX_ENTRIES || zip.index_for_name("manifest.txt").is_none() {
        return Err(Refusal::NotAReport);
    }
    let mut found = Found {
        files: 0,
        has_dump: false,
    };
    let mut texts = 0;
    for index in 0..zip.len() {
        let entry = zip.by_index(index).map_err(|_| Refusal::NotAReport)?;
        found.files += 1;
        let name = entry.name().map_err(|_| Refusal::NotAReport)?;
        let name = name.to_ascii_lowercase();
        found.has_dump |= name.ends_with(DUMP);
        if name.ends_with(DUMP) || name.ends_with(RECORDING) {
            continue;
        }
        // The size in the zip is only what somebody wrote there.
        let mut text = Vec::new();
        let read = entry.take(MAX_TEXT_BYTES + 1).read_to_end(&mut text);
        read.map_err(|_| Refusal::NotAReport)?;
        texts += text.len() as u64;
        if text.len() as u64 > MAX_TEXT_BYTES || texts > MAX_TEXTS_BYTES {
            return Err(Refusal::NotAReport);
        }
        let text = String::from_utf8_lossy(&text);
        if let Some(kind) = text.lines().find_map(credential) {
            return Err(Refusal::Credential(kind));
        }
    }
    Ok(found)
}

/// The kind of the credential in a line, if there is one. The launcher took them all out, by the same
/// rules and more of them: this is for a launcher that did not.
fn credential(line: &str) -> Option<&'static str> {
    const NAMES: [(&str, &str); 4] = [
        ("license_key", "license_key_in_report"),
        ("license-key", "license_key_in_report"),
        ("password", "password_in_report"),
        ("token", "token_in_report"),
    ];
    let lower = line.to_ascii_lowercase();
    for (at, _) in lower.match_indices(['=', ':']) {
        // `name = value`, `name: value` and `"name": "value"`.
        let name = lower[..at].trim_end_matches([' ', '\t', '"', '\'']);
        let value = lower[at + 1..].trim_start().trim_start_matches(['"', '\'']);
        if value.is_empty() || value.starts_with(REDACTED) {
            continue;
        }
        if let Some((_, kind)) = NAMES.iter().find(|(it, _)| name.ends_with(it)) {
            return Some(kind);
        }
    }
    // Long enough for a token: `the bearer token is missing` is none.
    const SHORTEST_TOKEN: usize = 20;
    let is_token = |it: char| it.is_ascii_alphanumeric() || "-._~+/=".contains(it);
    let mut bearers = lower
        .match_indices("bearer ")
        .map(|(at, it)| &lower[at + it.len()..]);
    bearers
        .any(|after| after.len() - after.trim_start_matches(is_token).len() >= SHORTEST_TOKEN)
        .then_some("bearer_token_in_report")
}

/// Writes the row, if the account is still there and has room.
async fn keep(state: &AppState, account: &str, id: &str, bytes: u64, found: &Found) -> Answer<()> {
    let bytes = i64::try_from(bytes).map_err(|_| Refusal::TooLarge)?;
    let mut tx = state.pool.begin().await?;
    // One upload of an account at a time gets past here, or two could take the same room.
    query(
        "SELECT FROM account.account WHERE id = $1::text::uuid AND disabled_at IS NULL \
         FOR NO KEY UPDATE",
    )
    .bind(account)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Refusal::Token)?;
    let done = query(
        "INSERT INTO report.diagnostics (id, account_id, bytes, files, has_dump, created_at) \
         SELECT $1::text::uuid, $2::text::uuid, $3, $4, $5, to_timestamp($6::bigint / 1000.0) \
         WHERE $3 + (SELECT coalesce(sum(bytes), 0) FROM report.diagnostics \
             WHERE account_id = $2::text::uuid) <= $7",
    )
    .bind(id)
    .bind(account)
    .bind(bytes)
    .bind(found.files)
    .bind(found.has_dump)
    .bind(state.clock.unix_ms())
    .bind(MAX_STORED_BYTES)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Refusal::Full);
    }
    tx.commit().await?;
    Ok(())
}

async fn fetch(State(state): State<AppState>, UrlPath(id): UrlPath<String>) -> Response {
    let missing = || json_error(StatusCode::NOT_FOUND, "not_found");
    let (Some(folder), Ok(id)) = (&state.reports_dir, uuid_number(&id)) else {
        return missing();
    };
    // The name of the file is what the database returns, and not what was asked.
    let row = query("SELECT id::text FROM report.diagnostics WHERE id = $1::text::uuid")
        .bind(format!("{id:032x}"))
        .fetch_optional(&state.pool)
        .await;
    let id: String = match row.and_then(|row| row.map(|row| row.try_get("id")).transpose()) {
        Ok(Some(id)) => id,
        Ok(None) => return missing(),
        Err(error) => return Refusal::from(error).into_response(),
    };
    let path = file_of(folder, &id);
    // shortcut: a whole report in memory, for one administrator at a time; stream it when there are more.
    let read = tokio::task::spawn_blocking(move || fs::read(path)).await;
    match read.unwrap_or_else(|error| Err(io::Error::other(error))) {
        Ok(zip) => {
            tracing::info!(event = "report_read", report = %id, "an administrator read a report");
            ([(header::CONTENT_TYPE, "application/zip")], zip).into_response()
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => missing(),
        Err(error) => Refusal::from(error).into_response(),
    }
}

/// Deletes the reports made at `before_ms` or earlier, and returns how many. A row goes after its
/// file, so that one that could not be deleted is tried again.
pub(crate) async fn forget(state: &AppState, before_ms: i64) -> Result<u64> {
    let Some(folder) = state.reports_dir.clone() else {
        return Ok(0);
    };
    let rows = query(
        "SELECT id::text FROM report.diagnostics \
         WHERE created_at <= to_timestamp($1::bigint / 1000.0)",
    )
    .bind(before_ms)
    .fetch_all(&state.pool)
    .await?;
    let ids = rows.iter().map(|row| row.try_get::<String, _>("id"));
    let ids: Vec<_> = ids.collect::<std::result::Result<_, _>>()?;
    let files: Vec<_> = ids.iter().map(|id| file_of(&folder, id)).collect();
    let deleted = tokio::task::spawn_blocking(move || {
        files
            .iter()
            .try_for_each(|file| match fs::remove_file(file) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            })
    });
    let deleted = deleted
        .await
        .unwrap_or_else(|error| Err(io::Error::other(error)));
    deleted?;
    let done = query("DELETE FROM report.diagnostics WHERE id = ANY($1::text[]::uuid[])")
        .bind(ids)
        .execute(&state.pool)
        .await?;
    Ok(done.rows_affected())
}

/// Deletes what uploads left behind when the services were killed. Call it before there are new ones.
pub(crate) fn clear_unfinished(folder: &Path) {
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    for path in files.map(|file| file.path()) {
        if path.extension().is_some_and(|it| it == "part")
            && let Err(error) = fs::remove_file(&path)
        {
            tracing::warn!(event = "report_error", error = %error, "an old upload is still there");
        }
    }
}

#[cfg(test)]
mod tests;
