//! Moderation of the master list: players report a server, and an administrator decides.
//!
//! A name, a tag and a player count are what an operator says of itself, and nobody can check them
//! before a player is there. So enough reports hide a server from the browser until an administrator
//! has looked. That is all we can do to a server, and all we want to: it runs on, players join it by
//! its address, and they get tickets for it (services.md §6.4, ADR-0041). No answer tells the operator or a player who reported.

use axum::Router;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{from_fn_with_state, map_response};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::{Value, json};
use sixm_security::key::PUBLIC_KEY_LEN;
use sqlx_core::query::query;
use sqlx_core::row::Row;

use crate::account::{internal_error, invalid_fields, json_error, json_rejection_error, no_store};
use crate::admin::administrator;
use crate::app::AppState;
use crate::listing::public_key;
use crate::rate_limit::{Limit, Limited};
use crate::session::{Body, Standing, bearer, standing, unix_secs, uuid_number};
use crate::{Error, Result};

/// Different accounts that have to report a server before it is hidden.
const REPORTERS: i64 = 5;
/// The time in which they have to do it.
const WINDOW_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const CATEGORIES: [&str; 4] = [
    "impersonation",
    "abusive_name_or_tags",
    "fake_counts",
    "other",
];
const MAX_TEXT_BYTES: usize = 512;
/// The text, with every character escaped, and the rest.
const MAX_BODY_BYTES: usize = 4096;
/// Reports in one answer to an administrator.
const REPORTS_PER_PAGE: i64 = 100;

/// Nothing is against it.
const OK: i16 = 0;
/// Enough players reported it, and nobody has looked yet.
const FLAGGED: i16 = 1;
/// An administrator took it off.
const DELISTED: i16 = 2;

/// Names of servers that would pass for ours, as [`folded`] writes them.
///
/// Only the whole name counts, so "Paris RP on SixM" is fine. It is a small hurdle, not a proof.
pub(crate) const RESERVED_NAMES: [&str; 25] = [
    "sixm",
    "official",
    "sixmofficial",
    "officialsixm",
    "officialserver",
    "theofficialserver",
    "sixmofficialserver",
    "officialsixmserver",
    "sixmserver",
    "sixmservers",
    "thesixmserver",
    "sixmteam",
    "sixmstaff",
    "sixmadmin",
    "sixmsupport",
    "sixmhelp",
    "sixmdev",
    "sixmdevelopers",
    "sixmproject",
    "sixmnetwork",
    "sixmlauncher",
    "sixmhub",
    "sixmtest",
    "realsixm",
    "therealsixm",
];

pub(crate) fn router(state: &AppState) -> Router<AppState> {
    Router::new()
        .route("/v1/server-reports", get(open_reports))
        .route("/v1/servers/{id}/moderation", post(decide))
        .route_layer(from_fn_with_state(state.clone(), administrator))
        .route("/v1/server-reports", post(report))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(map_response(no_store))
}

/// The letters and digits of `name` in lower case, and a digit that passes for a letter as that one.
pub(crate) fn folded(name: &str) -> String {
    let characters = name.chars().filter(|it| it.is_alphanumeric());
    characters
        .flat_map(char::to_lowercase)
        .map(|it| match it {
            '0' => 'o',
            '1' => 'i',
            '4' => 'a',
            '5' => 's',
            other => other,
        })
        .collect()
}

/// Whether so many more players than half a minute ago are hard to believe. It only counts, since
/// a server that restarts can fill up as fast.
pub(crate) fn is_implausible(before: i32, now: u16, most: u32) -> bool {
    const FEW: i64 = 32;
    let more = i64::from(now) - i64::from(before);
    more >= FEW && more * 2 >= i64::from(most)
}

/// Why a request of this module was refused.
#[derive(Debug)]
enum Refusal {
    Token,
    EmailNotVerified,
    /// There is no such server.
    NotFound,
    Limited(Limited),
    Failed(Error),
}

impl From<Limited> for Refusal {
    fn from(limited: Limited) -> Self {
        Self::Limited(limited)
    }
}

impl<E: Into<Error>> From<E> for Refusal {
    fn from(error: E) -> Self {
        Self::Failed(error.into())
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        match self {
            Self::Token => json_error(StatusCode::UNAUTHORIZED, "invalid_token"),
            Self::EmailNotVerified => json_error(StatusCode::FORBIDDEN, "email_not_verified"),
            Self::NotFound => json_error(StatusCode::NOT_FOUND, "not_found"),
            Self::Limited(limited) => limited.into_response(),
            Self::Failed(error) => {
                tracing::error!(event = "moderation_error", error = %error, "request failed");
                internal_error()
            }
        }
    }
}

type Answer<T> = std::result::Result<T, Refusal>;

#[derive(Deserialize)]
struct ReportRequest {
    /// The key that the browser shows of the server, in unpadded base64url.
    server_key: String,
    category: String,
    #[serde(default)]
    text: String,
}

async fn report(
    State(state): State<AppState>,
    headers: HeaderMap,
    request: Body<ReportRequest>,
) -> Response {
    let Some(session) = bearer(&state, &headers) else {
        return Refusal::Token.into_response();
    };
    let account = session.account.to_le_bytes();
    if let Err(limited) = state.limiter.take(Limit::ServerReportAccount, account) {
        return limited.into_response();
    }
    let request = match request {
        Ok(Json(request)) => request,
        Err(rejection) => return json_rejection_error(&rejection),
    };
    let server_key = public_key(&request.server_key);
    let is_text = |it: char| it == '\n' || !it.is_control();
    let fields = [
        ("server_key", server_key.is_some()),
        ("category", CATEGORIES.contains(&&*request.category)),
        (
            "text",
            request.text.len() <= MAX_TEXT_BYTES && request.text.chars().all(is_text),
        ),
    ];
    let (Some(server_key), true) = (server_key, fields.iter().all(|(_, is_good)| *is_good)) else {
        let bad = fields.into_iter().filter(|(_, is_good)| !is_good);
        return invalid_fields(bad.map(|(field, _)| field).collect());
    };
    let stored = async {
        // A report hides a server, so it takes what a ticket takes: accounts must not be free.
        match standing(&state, &session).await? {
            Standing::Ended => return Err(Refusal::Token),
            Standing::EmailNotVerified => return Err(Refusal::EmailNotVerified),
            Standing::Good => {}
        }
        let reporter = format!("{:032x}", session.account);
        store(&state, &reporter, &server_key, &request).await
    };
    match stored.await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(refusal) => refusal.into_response(),
    }
}

/// Keeps the report, and hides the server if that was one too many.
async fn store(
    state: &AppState,
    reporter: &str,
    server_key: &[u8; PUBLIC_KEY_LEN],
    request: &ReportRequest,
) -> Answer<()> {
    let now_ms = state.clock.unix_ms();
    // Also for a server that is hidden or silent: "not there" would tell that it is moderated.
    let row = query(
        "INSERT INTO listing.server_report \
             (server_id, reporter_account_id, category, text, created_at) \
         SELECT s.id, $2::text::uuid, $3, $4, to_timestamp($5::bigint / 1000.0) \
         FROM listing.server s WHERE s.public_key = $1 ORDER BY s.last_heartbeat_at DESC LIMIT 1 \
         RETURNING server_id::text",
    )
    .bind(server_key.to_vec())
    .bind(reporter)
    .bind(&request.category)
    .bind(&request.text)
    .bind(now_ms)
    .fetch_optional(&state.pool)
    .await?
    .ok_or(Refusal::NotFound)?;
    let server: String = row.try_get("server_id")?;
    tracing::info!(event = "server_reported", server = %server, category = request.category, "report kept");

    // After the report is there for everybody, so of two at the same time the later one sees both.
    let done = query(
        "UPDATE listing.server s SET moderation = $2 WHERE s.id = $1::text::uuid \
             AND s.moderation = $3 AND $4 <= ( \
                 SELECT count(DISTINCT r.reporter_account_id) FROM listing.server_report r \
                 WHERE r.server_id = s.id AND r.created_at > \
                     greatest(to_timestamp($5::bigint / 1000.0), s.moderated_at))",
    )
    .bind(&server)
    .bind(FLAGGED)
    .bind(OK)
    .bind(REPORTERS)
    .bind(now_ms.saturating_sub(WINDOW_MS))
    .execute(&state.pool)
    .await?;
    if done.rows_affected() > 0 {
        tracing::warn!(event = "server_flagged", server = %server, "reports hide a server");
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Decision {
    /// Nothing is wrong: it is on the list again, and the reports so far are done.
    Clear,
    /// It stays off the list until it is cleared, whatever it sends.
    Delist,
}

#[derive(Deserialize)]
struct DecisionRequest {
    decision: Decision,
}

async fn decide(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Body<DecisionRequest>,
) -> Response {
    let decision = match request {
        Ok(Json(request)) => request.decision,
        Err(rejection) => return json_rejection_error(&rejection),
    };
    match apply(&state, &id, decision).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(refusal) => refusal.into_response(),
    }
}

async fn apply(state: &AppState, id: &str, decision: Decision) -> Answer<()> {
    let id = uuid_number(id).map_err(|_| Refusal::NotFound)?;
    let id = format!("{id:032x}");
    let moderation = match decision {
        Decision::Clear => OK,
        Decision::Delist => DELISTED,
    };
    let done = query(
        "UPDATE listing.server SET moderation = $2, \
             moderated_at = to_timestamp($3::bigint / 1000.0) WHERE id = $1::text::uuid",
    )
    .bind(&id)
    .bind(moderation)
    .bind(state.clock.unix_ms())
    .execute(&state.pool)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Refusal::NotFound);
    }
    tracing::info!(event = "server_moderated", server = %id, ?decision, "an administrator decided");
    Ok(())
}

async fn open_reports(State(state): State<AppState>) -> Response {
    match reports(&state).await {
        Ok(reports) => Json(json!({ "reports": reports })).into_response(),
        Err(error) => Refusal::Failed(error).into_response(),
    }
}

/// The reports since the last decision about each server: hidden servers first, then the oldest.
async fn reports(state: &AppState) -> Result<Vec<Value>> {
    let rows = query(
        "SELECT s.id::text AS server, s.name, s.address, s.moderation, r.category, r.text, \
             r.reporter_account_id::text AS reporter, \
             (extract(epoch FROM r.created_at) * 1000)::bigint AS created_ms \
         FROM listing.server_report r JOIN listing.server s ON s.id = r.server_id \
         WHERE r.created_at > coalesce(s.moderated_at, '-infinity') \
         ORDER BY s.moderation = $1 DESC, r.created_at, r.id LIMIT $2",
    )
    .bind(FLAGGED)
    .bind(REPORTS_PER_PAGE)
    .fetch_all(&state.pool)
    .await?;
    let reports = rows.iter().map(|row| {
        let text = |column| row.try_get::<String, _>(column);
        Ok(json!({
            "server_id": text("server")?,
            "name": text("name")?,
            "address": text("address")?,
            "is_hidden": row.try_get::<i16, _>("moderation")? != OK,
            "category": text("category")?,
            "text": text("text")?,
            "reporter": text("reporter")?,
            "created_at": unix_secs(row.try_get("created_ms")?),
        }))
    });
    reports.collect()
}

#[cfg(test)]
mod tests;
