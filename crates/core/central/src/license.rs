//! License context router: license keys, certificates, rotation and revocation.
//!
//! An administrator makes a license and gets its key once. With that key, a server asks for a
//! certificate over a public key it made itself; asking with another public key moves the license to
//! that one (services.md §5).

use argon2::password_hash::rand_core::{OsRng, RngCore};
use axum::Router;
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{Next, from_fn_with_state, map_response};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::post;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sixm_security::{
    KeyPurpose, LICENSE_ARTIFACT_LIFETIME_SECS, LicenseClaims, PublicKey, Validity,
    key::PUBLIC_KEY_LEN,
};
use sqlx_core::query::query;
use sqlx_core::row::Row;
use zeroize::Zeroizing;

use crate::Error;
use crate::account::{
    email_is_valid, internal_error, invalid_fields, json_error, json_rejection_error, no_store,
};
use crate::app::AppState;
use crate::session::{Body, bearer_text, unix_secs, uuid_number};

/// Length of a license key before its base64url text.
const LICENSE_KEY_BYTES: usize = 32;
/// Lifetime of a license (1 year).
const LICENSE_TTL_MS: i64 = LICENSE_ARTIFACT_LIFETIME_SECS as i64 * 1000;
/// How long the old public key of a license stays good after a rotation (7 days).
const ROTATION_WINDOW_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// Longest reason of a revocation, in characters.
const MAX_REASON_CHARS: usize = 500;

pub(crate) fn router(state: &AppState) -> Router<AppState> {
    Router::new()
        .route("/v1/licenses", post(issue))
        .route("/v1/licenses/{id}/revoke", post(revoke))
        .route_layer(from_fn_with_state(state.clone(), administrator))
        .route("/v1/licenses/certificates", post(certificate))
        .layer(DefaultBodyLimit::max(state.max_auth_body_bytes))
        .layer(map_response(no_store))
}

/// Lets a request through if it has the admin token.
pub(crate) async fn administrator(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let Some(token) = bearer_text(request.headers()) else {
        return json_error(StatusCode::UNAUTHORIZED, "admin_token_required");
    };
    // Two hashes are compared: the time tells nothing about the token.
    if state.admin_token != Some(Sha256::digest(token).into()) {
        tracing::warn!(event = "admin_refused", "a request had a wrong admin token");
        return json_error(StatusCode::FORBIDDEN, "wrong_admin_token");
    }
    next.run(request).await
}

/// Why a license request was refused.
enum Refusal {
    /// No license has this key.
    UnknownKey,
    /// The license is revoked or has expired.
    Inactive,
    /// Another license has this public key.
    ServerKeyInUse,
    /// No license has this id.
    NotFound,
    Failed(Error),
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
            Self::UnknownKey => json_error(StatusCode::UNAUTHORIZED, "invalid_license_key"),
            Self::Inactive => json_error(StatusCode::FORBIDDEN, "license_inactive"),
            Self::ServerKeyInUse => json_error(StatusCode::CONFLICT, "server_key_in_use"),
            Self::NotFound => json_error(StatusCode::NOT_FOUND, "not_found"),
            Self::Failed(error) => {
                tracing::error!(event = "license_error", error = %error, "license request failed");
                internal_error()
            }
        }
    }
}

type Answer<T> = std::result::Result<T, Refusal>;

#[derive(Deserialize)]
struct IssueRequest {
    operator_email: String,
    /// `0`, the default, is no cap.
    #[serde(default)]
    max_players: i32,
}

#[derive(Serialize)]
struct IssueResponse {
    license_id: String,
    /// Unpadded base64url. This answer is the only place it is ever shown.
    license_key: String,
    /// In Unix seconds.
    expires_at: u64,
}

async fn issue(State(state): State<AppState>, request: Body<IssueRequest>) -> Response {
    let request = match request {
        Ok(Json(request)) => request,
        Err(rejection) => return json_rejection_error(&rejection),
    };
    let mut fields = Vec::new();
    if !email_is_valid(&request.operator_email) {
        fields.push("operator_email");
    }
    if request.max_players < 0 {
        fields.push("max_players");
    }
    if !fields.is_empty() {
        return invalid_fields(fields);
    }
    match add_license(&state, &request).await {
        Ok(license) => (StatusCode::CREATED, Json(license)).into_response(),
        Err(refusal) => refusal.into_response(),
    }
}

async fn add_license(state: &AppState, request: &IssueRequest) -> Answer<IssueResponse> {
    let mut key = Zeroizing::new([0; LICENSE_KEY_BYTES]);
    OsRng.fill_bytes(key.as_mut_slice());
    let now_ms = state.clock.unix_ms();
    let expires_ms = now_ms.saturating_add(LICENSE_TTL_MS);
    let row = query(
        "INSERT INTO license.license (key_hash, operator_email, max_players, issued_at, expires_at) \
         VALUES ($1, $2::text::citext, $3, to_timestamp($4::bigint / 1000.0), \
             to_timestamp($5::bigint / 1000.0)) RETURNING id::text",
    )
    .bind(Sha256::digest(key.as_slice()).to_vec())
    .bind(&request.operator_email)
    .bind(request.max_players)
    .bind(now_ms)
    .bind(expires_ms)
    .fetch_one(&state.pool)
    .await?;
    let license_id: String = row.try_get("id")?;
    tracing::info!(event = "license_issued", license = %license_id, "license issued");
    Ok(IssueResponse {
        license_id,
        license_key: URL_SAFE_NO_PAD.encode(key.as_slice()),
        expires_at: unix_secs(expires_ms),
    })
}

#[derive(Deserialize)]
struct CertificateRequest {
    /// The public key of the server, in unpadded base64url.
    server_key: String,
}

#[derive(Serialize)]
struct CertificateResponse {
    /// Unpadded base64url.
    certificate: String,
    /// In Unix seconds.
    expires_at: u64,
    /// Until when the public key before this one stays good, in Unix seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_until: Option<u64>,
}

async fn certificate(
    State(state): State<AppState>,
    headers: HeaderMap,
    request: Body<CertificateRequest>,
) -> Response {
    let request = match request {
        Ok(Json(request)) => request,
        Err(rejection) => return json_rejection_error(&rejection),
    };
    let Some(server_key) = public_key(&request.server_key) else {
        return invalid_fields(vec!["server_key"]);
    };
    let key = bearer_text(&headers).and_then(|text| URL_SAFE_NO_PAD.decode(text).ok());
    let Some(key) = key.map(Zeroizing::new) else {
        return Refusal::UnknownKey.into_response();
    };
    match sign_certificate(&state, &key, server_key).await {
        Ok(certificate) => Json(certificate).into_response(),
        Err(refusal) => refusal.into_response(),
    }
}

/// `None` as well for 32 bytes that are not a point of the curve: nothing could ever verify.
pub(crate) fn public_key(text: &str) -> Option<[u8; PUBLIC_KEY_LEN]> {
    let bytes = URL_SAFE_NO_PAD.decode(text).ok()?.try_into().ok()?;
    PublicKey::from_bytes(&bytes).ok().map(|_| bytes)
}

async fn sign_certificate(
    state: &AppState,
    license_key: &[u8],
    server_key: [u8; PUBLIC_KEY_LEN],
) -> Answer<CertificateResponse> {
    let now_ms = state.clock.unix_ms();
    let mut tx = state.pool.begin().await?;
    let row = query(
        "SELECT id::text, server_key, max_players, \
             (extract(epoch FROM previous_until) * 1000)::bigint AS previous_until_ms, \
             (extract(epoch FROM expires_at) * 1000)::bigint AS expires_ms, \
             status = 0 AND expires_at > to_timestamp($2::bigint / 1000.0) AS active \
         FROM license.license WHERE key_hash = $1 FOR UPDATE",
    )
    .bind(Sha256::digest(license_key).to_vec())
    .bind(now_ms)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Refusal::UnknownKey)?;
    if !row.try_get::<bool, _>("active")? {
        return Err(Refusal::Inactive);
    }
    let id: String = row.try_get("id")?;
    let bound: Option<Vec<u8>> = row.try_get("server_key")?;
    let mut previous_until: Option<i64> = row.try_get("previous_until_ms")?;
    if bound.as_deref() != Some(&server_key) {
        previous_until = bound.is_some().then(|| now_ms + ROTATION_WINDOW_MS);
        query(
            "UPDATE license.license SET previous_key = server_key, server_key = $2, \
                 previous_until = to_timestamp($3::bigint / 1000.0) WHERE id = $1::text::uuid",
        )
        .bind(&id)
        .bind(server_key.to_vec())
        .bind(previous_until)
        .execute(&mut *tx)
        .await
        .map_err(|error| match error.as_database_error() {
            Some(database) if database.is_unique_violation() => Refusal::ServerKeyInUse,
            _ => error.into(),
        })?;
    }

    let (kid, key) = state.keys.newest(KeyPurpose::License)?;
    let expires_at = unix_secs(row.try_get("expires_ms")?);
    let max_players: i32 = row.try_get("max_players")?;
    let certificate = LicenseClaims {
        kid,
        validity: Validity {
            issued_at: unix_secs(now_ms),
            expires_at,
        },
        license: uuid_number(&id)?,
        server_key,
        // The column is never negative; if it were, one player is the safe reading, not "no cap".
        max_players: u32::try_from(max_players).unwrap_or(1),
    }
    .encode(&key);
    tx.commit().await?;
    tracing::info!(
        event = "certificate_signed",
        license = %id,
        rotated = bound.is_some_and(|bound| bound != server_key),
        "license certificate signed"
    );
    Ok(CertificateResponse {
        certificate: URL_SAFE_NO_PAD.encode(certificate),
        expires_at,
        previous_until: previous_until
            .filter(|&until| until > now_ms)
            .map(unix_secs),
    })
}

#[derive(Deserialize)]
struct RevokeRequest {
    reason: String,
}

async fn revoke(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Body<RevokeRequest>,
) -> Response {
    let reason = match request {
        Ok(Json(request)) => request.reason,
        Err(rejection) => return json_rejection_error(&rejection),
    };
    if reason.trim().is_empty()
        || reason.chars().count() > MAX_REASON_CHARS
        || reason.chars().any(char::is_control)
    {
        return invalid_fields(vec!["reason"]);
    }
    match end_license(&state, &id, &reason).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(refusal) => refusal.into_response(),
    }
}

/// Revokes the license and takes its server off the list. One that is revoked already keeps its date
/// and its reason.
async fn end_license(state: &AppState, id: &str, reason: &str) -> Answer<()> {
    let id = uuid_number(id).map_err(|_| Refusal::NotFound)?;
    let id = format!("{id:032x}");
    let mut tx = state.pool.begin().await?;
    let done = query(
        "UPDATE license.license SET status = 1, \
             revoked_at = coalesce(revoked_at, to_timestamp($2::bigint / 1000.0)), \
             revoke_reason = coalesce(revoke_reason, $3) WHERE id = $1::text::uuid",
    )
    .bind(&id)
    .bind(state.clock.unix_ms())
    .bind(reason)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Refusal::NotFound);
    }
    query("UPDATE listing.server SET listed = false WHERE id = $1::text::uuid")
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    tracing::info!(event = "license_revoked", license = %id, "license revoked");
    Ok(())
}

#[cfg(test)]
mod tests;
