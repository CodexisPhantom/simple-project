//! Listing context router: server registration, heartbeat and delist, and the sweeper.
//!
//! Every message is signed by the identity key of the server and has a sequence that only goes up,
//! so nobody else can move an address, and a captured message is worth nothing (services.md §6.4).
//! Any server may ask for a place: nobody has to know it before (ADR-0041).
//! What players read of the list is in `browser`.

use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use sixm_security::key::PUBLIC_KEY_LEN;
use sixm_security::listing::{
    Delist, Heartbeat, HeartbeatAck, ListingMessage, MAX_HEARTBEAT_BYTES, MAX_REGISTRATION_BYTES,
    Registered, Registration, SIGNATURE_HEADER, ServerStatus, read, server_id, verify,
};
use sixm_security::services::info::{MAX_NAME_CHARS, MAX_REGION_CHARS, are_tags, is_text};
use sixm_security::{Accounts, PublicKey, SIGNATURE_LEN, ServerAddress};
use sqlx_core::query::query;
use sqlx_core::row::Row;
use sqlx_postgres::PgRow;
use tokio::time::MissedTickBehavior;

use crate::account::{internal_error, invalid_fields, json_error};
use crate::app::AppState;
use crate::moderation::{folded, is_implausible};
use crate::rate_limit::{Limit, Limited, asking};
use crate::session::{Caller, uuid_number};
use crate::{Error, Result};

/// Seconds between two heartbeats of a server.
const HEARTBEAT_INTERVAL_S: u16 = 30;
/// A server that is silent for this long, three intervals, leaves the list.
pub(crate) const SILENCE_MS: i64 = 90_000;
/// Time between two passes of the sweeper.
const SWEEP_INTERVAL: Duration = Duration::from_secs(15);
const MAX_ADDRESS_CHARS: usize = 64;
pub(crate) const MAX_INFO_BYTES: usize = 1024;

pub(crate) fn router() -> Router<AppState> {
    let small = || DefaultBodyLimit::max(MAX_HEARTBEAT_BYTES);
    Router::new()
        .route("/v1/servers/{id}/heartbeat", post(heartbeat).layer(small()))
        .route("/v1/servers/{id}/delist", post(delist).layer(small()))
        .route(
            "/v1/servers",
            post(register).layer(DefaultBodyLimit::max(MAX_REGISTRATION_BYTES)),
        )
}

/// Why a message was refused.
#[derive(Debug)]
enum Refusal {
    /// The bytes are not the message of this route.
    Malformed,
    /// The key of this server did not sign the message.
    Signature,
    /// No server has this id.
    NotFound,
    /// The sequence is not above the last one.
    Stale,
    /// The name or a tag is one that would pass for ours.
    ReservedName,
    Fields(Vec<&'static str>),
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

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        match self {
            Self::Malformed => json_error(StatusCode::BAD_REQUEST, "invalid_request"),
            Self::Signature => json_error(StatusCode::UNAUTHORIZED, "invalid_signature"),
            Self::NotFound => json_error(StatusCode::NOT_FOUND, "not_found"),
            Self::Stale => json_error(StatusCode::CONFLICT, "stale_sequence"),
            Self::ReservedName => json_error(StatusCode::UNPROCESSABLE_ENTITY, "reserved_name"),
            Self::Fields(fields) => invalid_fields(fields),
            Self::Limited(limited) => limited.into_response(),
            Self::Failed(error) => {
                tracing::error!(event = "listing_error", error = %error, "listing request failed");
                internal_error()
            }
        }
    }
}

type Answer<T> = std::result::Result<T, Refusal>;

fn signature(headers: &HeaderMap) -> Answer<[u8; SIGNATURE_LEN]> {
    let text = headers.get(SIGNATURE_HEADER).ok_or(Refusal::Signature)?;
    let bytes = URL_SAFE_NO_PAD.decode(text.as_bytes());
    let bytes = bytes.map_err(|_| Refusal::Signature)?;
    bytes.try_into().map_err(|_| Refusal::Signature)
}

/// As the column has it. No honest sequence comes near the limit: it starts at a time in ms.
fn sequence(sequence: u64) -> Answer<i64> {
    i64::try_from(sequence).map_err(|_| Refusal::Fields(vec!["sequence"]))
}

/// Charges the limit of a server for a new message. An old one is refused first: whoever sends it
/// again must not use up what the server itself needs.
fn charge(state: &AppState, limit: Limit, id: u128, sequence: i64, row: &PgRow) -> Answer<()> {
    let last: Option<i64> = row.try_get("last_sequence")?;
    if last.is_some_and(|last| last >= sequence) {
        return Err(Refusal::Stale);
    }
    Ok(state.limiter.take(limit, id.to_le_bytes())?)
}

/// The one spelling of `host:port`, or `None` if it is not one.
fn address(text: &str) -> Option<String> {
    let (host, port) = text.rsplit_once(':')?;
    let port: u16 = port.parse().ok().filter(|&port| port != 0)?;
    // Without the brackets, nobody can tell where an IPv6 address ends.
    if host.contains(':') && !host.starts_with('[') {
        return None;
    }
    let address = ServerAddress::new(host, port)?.to_string();
    (address.chars().count() <= MAX_ADDRESS_CHARS).then_some(address)
}

/// The fields of `status` that cannot go on the list.
fn bad_status(status: &ServerStatus) -> Vec<&'static str> {
    [
        ("players_online", status.players_online > status.max_players),
        ("max_players", status.max_players == 0),
        ("tick_rate", status.tick_rate == 0),
        ("address", address(&status.address).is_none()),
        ("region", !is_text(&status.region, MAX_REGION_CHARS)),
        ("tags", !are_tags(&status.tags)),
    ]
    .into_iter()
    .filter_map(|(field, is_bad)| is_bad.then_some(field))
    .collect()
}

/// Refuses a text that a player would take for a server of the project.
fn check_reserved<'a>(state: &AppState, texts: impl IntoIterator<Item = &'a String>) -> Answer<()> {
    let is_reserved = |text: &String| state.reserved_names.contains(&folded(text));
    if texts.into_iter().any(is_reserved) {
        return Err(Refusal::ReservedName);
    }
    Ok(())
}

/// `None` as well for 32 bytes that are not a point of the curve: nothing could ever verify.
pub(crate) fn public_key(text: &str) -> Option<[u8; PUBLIC_KEY_LEN]> {
    let bytes = URL_SAFE_NO_PAD.decode(text).ok()?.try_into().ok()?;
    PublicKey::from_bytes(&bytes).ok().map(|_| bytes)
}

/// The setting that a column has as its word.
pub(crate) fn accounts(word: &str) -> Accounts {
    let all = [Accounts::Required, Accounts::Off];
    let known = all.into_iter().find(|it| it.label() == word);
    known.unwrap_or(Accounts::Optional)
}

async fn register(
    State(state): State<AppState>,
    extensions: Extensions,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let caller = Caller::new(&extensions, &headers);
    match add_server(&state, &headers, &body, &caller, asking(&extensions)).await {
        Ok(registered) => registered.encode().into_response(),
        Err(refusal) => refusal.into_response(),
    }
}

async fn add_server(
    state: &AppState,
    headers: &HeaderMap,
    body: &[u8],
    caller: &Caller,
    network: [u8; 16],
) -> Answer<Registered> {
    let message: Registration = read(body).map_err(|_| Refusal::Malformed)?;
    verify::<Registration>(body, &signature(headers)?, &message.server_key)
        .map_err(|_| Refusal::Signature)?;
    let now_ms = state.clock.unix_ms();
    let number = server_id(&message.server_key);
    let id = format!("{number:032x}");
    let sequence = sequence(message.sequence)?;
    let known = query("SELECT last_sequence FROM listing.server WHERE id = $1::text::uuid")
        .bind(&id)
        .fetch_optional(&state.pool)
        .await?;
    match known {
        Some(row) => charge(state, Limit::Register, number, sequence, &row)?,
        // A key costs nothing, so a list full of servers that do not exist would not either.
        None => state.limiter.take(Limit::NewServer, network)?,
    }

    let status = &message.status;
    let mut fields = bad_status(status);
    if !is_text(&message.name, MAX_NAME_CHARS) {
        fields.push("name");
    }
    let info = Some(message.info.as_str()).filter(|info| info.len() <= MAX_INFO_BYTES);
    let info: Option<Map<String, Value>> = info.and_then(|info| serde_json::from_str(info).ok());
    // PostgreSQL has no zero character in JSON. And the browser sends what the services write: `1e15`
    // is longer there.
    let info = info.map(Value::Object).filter(|info| {
        !message.info.contains("\\u0000") && info.to_string().len() <= MAX_INFO_BYTES
    });
    let (Some(info), true) = (info, fields.is_empty()) else {
        if fields.is_empty() {
            fields.push("info");
        }
        return Err(Refusal::Fields(fields));
    };
    check_reserved(state, status.tags.iter().chain([&message.name]))?;

    let done = query(
        "INSERT INTO listing.server AS s (id, public_key, name, address, region, tags, \
             players_online, max_players, accounts, tick_rate, protocol_version, info, info_digest, \
             last_sequence, first_seen_at, last_heartbeat_at, observed_ip) \
         VALUES ($1::text::uuid, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, \
             to_timestamp($15::bigint / 1000.0), to_timestamp($15::bigint / 1000.0), \
             $16::text::inet) \
         ON CONFLICT (id) DO UPDATE SET name = excluded.name, \
             address = excluded.address, region = excluded.region, tags = excluded.tags, \
             players_online = excluded.players_online, max_players = excluded.max_players, \
             accounts = excluded.accounts, tick_rate = excluded.tick_rate, \
             protocol_version = excluded.protocol_version, \
             info = excluded.info, info_digest = excluded.info_digest, \
             last_sequence = excluded.last_sequence, listed = true, \
             last_heartbeat_at = excluded.last_heartbeat_at, observed_ip = excluded.observed_ip \
         WHERE s.last_sequence < excluded.last_sequence",
    )
    .bind(&id)
    .bind(message.server_key.to_vec())
    .bind(&message.name)
    .bind(address(&status.address))
    .bind(&status.region)
    .bind(&status.tags)
    .bind(i32::from(status.players_online))
    .bind(i32::from(status.max_players))
    .bind(status.accounts.label())
    .bind(i16::from(status.tick_rate))
    .bind(i32::from(status.protocol_version))
    .bind(info)
    .bind(Sha256::digest(&message.info)[..16].to_vec())
    .bind(sequence)
    .bind(now_ms)
    .bind(caller.ip.as_deref())
    .execute(&state.pool)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Refusal::Stale);
    }
    tracing::info!(event = "server_listed", server = %id, "server registered");
    Ok(Registered {
        server_id: number,
        next_interval_s: HEARTBEAT_INTERVAL_S,
    })
}

/// Reads a message for the server of the path and checks that this server signed it.
async fn from_server<M: ListingMessage>(
    state: &AppState,
    id: &str,
    headers: &HeaderMap,
    body: &[u8],
    named: impl Fn(&M) -> u128,
) -> Answer<(M, PgRow)> {
    let message: M = read(body).map_err(|_| Refusal::Malformed)?;
    let id = uuid_number(id).map_err(|_| Refusal::NotFound)?;
    if named(&message) != id {
        return Err(Refusal::Malformed);
    }
    let row = query(
        "SELECT public_key, last_sequence, players_online FROM listing.server \
         WHERE id = $1::text::uuid",
    )
    .bind(format!("{id:032x}"))
    .fetch_optional(&state.pool)
    .await?
    .ok_or(Refusal::NotFound)?;
    let key: Vec<u8> = row.try_get("public_key")?;
    let key = key.try_into().map_err(|_| Refusal::Signature)?;
    verify::<M>(body, &signature(headers)?, &key).map_err(|_| Refusal::Signature)?;
    Ok((message, row))
}

async fn heartbeat(
    State(state): State<AppState>,
    Path(id): Path<String>,
    extensions: Extensions,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let caller = Caller::new(&extensions, &headers);
    match beat(&state, &id, &headers, &body, &caller).await {
        Ok(ack) => ack.encode().into_response(),
        Err(refusal) => refusal.into_response(),
    }
}

async fn beat(
    state: &AppState,
    id: &str,
    headers: &HeaderMap,
    body: &[u8],
    caller: &Caller,
) -> Answer<HeartbeatAck> {
    let (message, row) = from_server(state, id, headers, body, |message: &Heartbeat| {
        message.server_id
    })
    .await?;
    let sequence = sequence(message.sequence)?;
    charge(state, Limit::Heartbeat, message.server_id, sequence, &row)?;
    let status = &message.status;
    let fields = bad_status(status);
    if !fields.is_empty() {
        return Err(Refusal::Fields(fields));
    }
    check_reserved(state, &status.tags)?;
    let before = row.try_get("players_online")?;
    if is_implausible(before, status.players_online, status.max_players.into()) {
        state.metrics.implausible_counts.add(1);
    }
    // It does not come back on the list this way: only a registration puts it there.
    let row = query(
        "UPDATE listing.server SET last_sequence = $2, address = $3, region = $4, \
             tags = $5, players_online = $6, max_players = $7, accounts = $8, tick_rate = $9, \
             protocol_version = $10, last_heartbeat_at = to_timestamp($11::bigint / 1000.0), \
             observed_ip = $12::text::inet \
         WHERE id = $1::text::uuid AND last_sequence < $2 RETURNING listed",
    )
    .bind(format!("{:032x}", message.server_id))
    .bind(sequence)
    .bind(address(&status.address))
    .bind(&status.region)
    .bind(&status.tags)
    .bind(i32::from(status.players_online))
    .bind(i32::from(status.max_players))
    .bind(status.accounts.label())
    .bind(i16::from(status.tick_rate))
    .bind(i32::from(status.protocol_version))
    .bind(state.clock.unix_ms())
    .bind(caller.ip.as_deref())
    .fetch_optional(&state.pool)
    .await?
    .ok_or(Refusal::Stale)?;
    Ok(HeartbeatAck {
        listed: row.try_get("listed")?,
        next_interval_s: HEARTBEAT_INTERVAL_S,
        signing_keys: Some(state.keys.key_list()),
    })
}

async fn delist(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match remove_server(&state, &id, &headers, &body).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(refusal) => refusal.into_response(),
    }
}

async fn remove_server(state: &AppState, id: &str, headers: &HeaderMap, body: &[u8]) -> Answer<()> {
    let (message, _) = from_server(state, id, headers, body, |message: &Delist| {
        message.server_id
    })
    .await?;
    let id = format!("{:032x}", message.server_id);
    let done = query(
        "UPDATE listing.server SET listed = false, last_sequence = $2 \
         WHERE id = $1::text::uuid AND last_sequence < $2",
    )
    .bind(&id)
    .bind(sequence(message.sequence)?)
    .execute(&state.pool)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Refusal::Stale);
    }
    tracing::info!(event = "server_delisted", server = %id, "server left the list");
    Ok(())
}

/// Takes every server off the list that was silent for too long, and returns how many.
pub(crate) async fn sweep(state: &AppState) -> Result<u64> {
    let done = query(
        "UPDATE listing.server SET listed = false \
         WHERE listed AND last_heartbeat_at <= to_timestamp($1::bigint / 1000.0)",
    )
    .bind(state.clock.unix_ms().saturating_sub(SILENCE_MS))
    .execute(&state.pool)
    .await?;
    let gone = done.rows_affected();
    state.metrics.listings_expired.add(gone);
    if gone > 0 {
        tracing::info!(
            event = "listings_expired",
            gone,
            "silent servers left the list"
        );
    }
    Ok(gone)
}

/// Sweeps until the task is dropped with the runtime.
pub(crate) async fn sweep_forever(state: AppState) {
    let mut ticks = tokio::time::interval(SWEEP_INTERVAL);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut is_failing = false;
    loop {
        ticks.tick().await;
        match sweep(&state).await {
            Ok(_) => is_failing = false,
            // Once for each outage, not every 15 seconds of it.
            Err(error) if !is_failing => {
                state.metrics.pass_errors.add(1);
                is_failing = true;
                tracing::error!(event = "sweep_error", error = %error, "sweep failed");
            }
            Err(_) => state.metrics.pass_errors.add(1),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
