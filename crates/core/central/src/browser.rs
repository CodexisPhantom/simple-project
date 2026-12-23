//! The server browser: pages of the master list, and what one server says of itself.
//!
//! Anybody may read it. A server is there while its last heartbeat is young and its license is good:
//! the query checks both, so nothing depends on when the sweeper last ran (services.md §7). An answer
//! has the fields of [`Listing`] and no more: not the operator, the license or the address the
//! heartbeats come from.

use axum::Router;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use serde_json::{Value, json};
use sixm_security::key::PUBLIC_KEY_LEN;
use sixm_security::listing::{LISTINGS_PER_PAGE, Listing, ListingPage, ServerDetail};
use sqlx_core::query::query;
use sqlx_core::row::Row;
use sqlx_postgres::PgRow;

use crate::account::{internal_error, json_error};
use crate::app::AppState;
use crate::license::public_key;
use crate::listing::{MAX_INFO_BYTES, SILENCE_MS};
use crate::session::unix_secs;
use crate::{Error, Result};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/servers", get(servers))
        .route("/v1/servers/{id}", get(server))
}

/// The servers a player may see, for a query that goes on with `AND`: `$1` is the time in ms, and
/// `$2` the time of the oldest heartbeat that still counts.
macro_rules! visible {
    () => {
        " FROM listing.server s JOIN license.license l ON l.id = s.id \
         WHERE s.listed AND s.moderation = 0 AND s.last_heartbeat_at > to_timestamp($2::bigint / 1000.0) \
             AND l.status = 0 AND l.expires_at > to_timestamp($1::bigint / 1000.0) \
             AND (l.server_key = s.public_key OR (l.previous_key = s.public_key \
                 AND l.previous_until > to_timestamp($1::bigint / 1000.0)))"
    };
}

/// A page before its order: `$3` to `$6` are the filters, and null is none.
macro_rules! browse {
    () => {
        concat!(
            "SELECT s.public_key, s.name, s.address, s.region, s.tags, s.players_online, \
                 s.max_players, s.protocol_version, \
                 (extract(epoch FROM s.last_heartbeat_at) * 1000)::bigint AS last_seen_ms",
            visible!(),
            " AND ($3::text IS NULL OR s.region = $3) \
              AND ($4::text IS NULL OR $4 = ANY (s.tags)) \
              AND ($5::integer IS NULL OR s.protocol_version = $5) \
              AND ($6::text IS NULL OR position(lower($6) IN lower(s.name)) > 0) \
             ORDER BY "
        )
    };
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Sort {
    /// The fullest first.
    #[default]
    Players,
    Name,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Format {
    #[default]
    Bitcode,
    /// To read an answer by eye.
    Json,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct BrowseQuery {
    /// The first page is 0.
    page: u16,
    region: Option<String>,
    tag: Option<String>,
    protocol: Option<u16>,
    /// A part of the name, in upper or lower case.
    name: Option<String>,
    sort: Sort,
    format: Format,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct DetailQuery {
    /// The digest of the detail the caller has, in unpadded base64url.
    digest: Option<String>,
    format: Format,
}

fn failed(error: &Error) -> Response {
    tracing::error!(event = "browser_error", error = %error, "browse request failed");
    internal_error()
}

async fn servers(
    State(state): State<AppState>,
    asked: std::result::Result<Query<BrowseQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(asked)) = asked else {
        return json_error(StatusCode::BAD_REQUEST, "invalid_request");
    };
    let page = match page(&state, &asked).await {
        Ok(page) => page,
        Err(error) => return failed(&error),
    };
    match asked.format {
        Format::Bitcode => page.encode().into_response(),
        Format::Json => {
            let servers: Vec<_> = page.servers.iter().map(listing_json).collect();
            Json(json!({"servers": servers, "has_more": page.has_more})).into_response()
        }
    }
}

fn listing_json(listing: &Listing) -> Value {
    json!({
        "server_key": URL_SAFE_NO_PAD.encode(listing.server_key),
        "name": listing.name,
        "address": listing.address,
        "region": listing.region,
        "tags": listing.tags,
        "players_online": listing.players_online,
        "max_players": listing.max_players,
        "protocol_version": listing.protocol_version,
        "last_seen": listing.last_seen,
    })
}

async fn page(state: &AppState, asked: &BrowseQuery) -> Result<ListingPage> {
    // PostgreSQL refuses a text with a zero byte, and no server has one.
    let texts = [&asked.region, &asked.tag, &asked.name];
    if texts.into_iter().flatten().any(|text| text.contains('\0')) {
        return Ok(ListingPage {
            servers: Vec::new(),
            has_more: false,
        });
    }
    // The id decides between equals, or a server could be on two pages or on none.
    let sql = match asked.sort {
        Sort::Players => concat!(browse!(), "s.players_online DESC, s.id LIMIT $7 OFFSET $8"),
        Sort::Name => concat!(browse!(), "lower(s.name), s.id LIMIT $7 OFFSET $8"),
    };
    let now_ms = state.clock.unix_ms();
    // One more than a page has, to know whether another one follows.
    let rows = query(sql)
        .bind(now_ms)
        .bind(now_ms.saturating_sub(SILENCE_MS))
        .bind(asked.region.as_deref())
        .bind(asked.tag.as_deref())
        .bind(asked.protocol.map(i32::from))
        .bind(asked.name.as_deref())
        .bind(LISTINGS_PER_PAGE as i64 + 1)
        .bind(i64::from(asked.page) * LISTINGS_PER_PAGE as i64)
        .fetch_all(&state.pool)
        .await?;
    let servers = rows.iter().take(LISTINGS_PER_PAGE).map(listing);
    Ok(ListingPage {
        servers: servers.collect::<Result<_>>()?,
        has_more: rows.len() > LISTINGS_PER_PAGE,
    })
}

fn listing(row: &PgRow) -> Result<Listing> {
    let key: Vec<u8> = row.try_get("public_key")?;
    // The columns are filled from numbers of this size.
    let count = |column| -> Result<u16> {
        Ok(u16::try_from(row.try_get::<i32, _>(column)?).unwrap_or(u16::MAX))
    };
    Ok(Listing {
        server_key: key
            .try_into()
            .map_err(|_| Error::Database(sqlx_core::Error::Decode("a key has 32 bytes".into())))?,
        name: row.try_get("name")?,
        address: row.try_get("address")?,
        region: row.try_get("region")?,
        tags: row.try_get("tags")?,
        players_online: count("players_online")?,
        max_players: count("max_players")?,
        protocol_version: count("protocol_version")?,
        last_seen: unix_secs(row.try_get("last_seen_ms")?),
    })
}

async fn server(
    State(state): State<AppState>,
    Path(id): Path<String>,
    asked: std::result::Result<Query<DetailQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(asked)) = asked else {
        return json_error(StatusCode::BAD_REQUEST, "invalid_request");
    };
    let detail = match public_key(&id) {
        Some(key) => detail(&state, &key).await,
        None => Ok(None),
    };
    let detail = match detail {
        Ok(Some(detail)) => detail,
        Ok(None) => return json_error(StatusCode::NOT_FOUND, "not_found"),
        Err(error) => return failed(&error),
    };
    let digest = URL_SAFE_NO_PAD.encode(detail.digest);
    if asked.digest.as_deref() == Some(&digest) {
        return StatusCode::NO_CONTENT.into_response();
    }
    match asked.format {
        Format::Bitcode => detail.encode().into_response(),
        Format::Json => Json(json!({"digest": digest, "info": detail.info})).into_response(),
    }
}

async fn detail(state: &AppState, key: &[u8; PUBLIC_KEY_LEN]) -> Result<Option<ServerDetail>> {
    let now_ms = state.clock.unix_ms();
    let row = query(concat!(
        "SELECT s.info, s.info_digest",
        visible!(),
        " AND s.public_key = $3"
    ))
    .bind(now_ms)
    .bind(now_ms.saturating_sub(SILENCE_MS))
    .bind(key.to_vec())
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let digest: Vec<u8> = row.try_get("info_digest")?;
    let info = row.try_get::<Value, _>("info")?.to_string();
    Ok(Some(ServerDetail {
        digest: digest.try_into().unwrap_or_default(),
        // A registration has the same limit; a row may be older than that.
        info: Some(info)
            .filter(|info| info.len() <= MAX_INFO_BYTES)
            .unwrap_or_else(|| "{}".to_owned()),
    }))
}

#[cfg(test)]
mod tests;
