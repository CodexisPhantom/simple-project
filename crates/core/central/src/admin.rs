//! What an administrator does about accounts: end their sessions, and give somebody their data
//! (services.md §13).

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::StatusCode;
use axum::middleware::{Next, from_fn_with_state, map_response};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::post;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx_core::query::query;
use sqlx_core::row::Row;

use crate::Result;
use crate::account::{internal_error, json_error, json_rejection_error, no_store};
use crate::app::AppState;
use crate::session::{Body, bearer_text};

pub(crate) fn router(state: &AppState) -> Router<AppState> {
    Router::new()
        .route("/v1/sessions/revoke-all", post(revoke_all))
        .route("/v1/account-exports", post(export))
        .route_layer(from_fn_with_state(state.clone(), administrator))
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

/// Whose sessions end.
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Whose {
    /// The account with this address.
    Email(String),
    /// Of everybody, once a key that signs sessions leaked. It has to say `true`.
    Everybody(bool),
}

async fn revoke_all(State(state): State<AppState>, request: Body<Whose>) -> Response {
    let ended = match request {
        Ok(Json(Whose::Email(email))) => end_sessions_of(&state, &email).await,
        Ok(Json(Whose::Everybody(true))) => end_every_session(&state).await.map(Some),
        Ok(Json(Whose::Everybody(false))) => Ok(Some(0)),
        Err(rejection) => return json_rejection_error(&rejection),
    };
    match ended {
        Ok(Some(sessions)) => {
            tracing::warn!(event = "sessions_revoked", sessions, "by an administrator");
            Json(json!({ "sessions": sessions })).into_response()
        }
        Ok(None) => json_error(StatusCode::NOT_FOUND, "not_found"),
        Err(error) => failed(&error),
    }
}

fn failed(error: &crate::Error) -> Response {
    tracing::error!(event = "admin_error", error = %error, "request failed");
    internal_error()
}

/// `None` if no account has the address.
async fn end_sessions_of(state: &AppState, email: &str) -> Result<Option<u64>> {
    let mut tx = state.pool.begin().await?;
    // The lock holds off a login or a refresh that runs next to it, which would add a session.
    let account =
        query("SELECT id::text FROM account.account WHERE email = $1::text::citext FOR UPDATE")
            .bind(email)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(account) = account else {
        return Ok(None);
    };
    let account: String = account.try_get("id")?;
    let ended = crate::session::revoke_all(&mut tx, &account, state.clock.unix_ms()).await?;
    tx.commit().await?;
    Ok(Some(ended))
}

async fn end_every_session(state: &AppState) -> Result<u64> {
    let mut tx = state.pool.begin().await?;
    // Waits for each login and refresh that has begun, and holds off the others: a refresh takes its
    // row before it adds the next one, and that one would live on.
    query("LOCK TABLE session.session IN EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await?;
    let done = query(
        "UPDATE session.session SET revoked_at = to_timestamp($1::bigint / 1000.0) \
         WHERE revoked_at IS NULL",
    )
    .bind(state.clock.unix_ms())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(done.rows_affected())
}

#[derive(Deserialize)]
struct ExportRequest {
    /// In the body, because an address in the path would end up in logs.
    email: String,
}

async fn export(State(state): State<AppState>, request: Body<ExportRequest>) -> Response {
    let email = match request {
        Ok(Json(request)) => request.email,
        Err(rejection) => return json_rejection_error(&rejection),
    };
    match data_of(&state, &email).await {
        Ok(Some(data)) => {
            tracing::info!(event = "account_exported", account = %data["account"]["id"], "exported");
            Json(data).into_response()
        }
        Ok(None) => json_error(StatusCode::NOT_FOUND, "not_found"),
        Err(error) => failed(&error),
    }
}

/// Everything that is kept about the account with this address, each column by name: a new one with a
/// secret in it does not get out by itself. There is no password, token or code in it, not even hashed.
async fn data_of(state: &AppState, email: &str) -> Result<Option<Value>> {
    let row = query(
        "SELECT json_build_object( \
             'account', (SELECT to_json(it) FROM (SELECT a.id, a.email, a.display_name, a.created_at, \
                 a.email_verified_at, a.password_changed_at, a.disabled_at) it), \
             'sessions', (SELECT coalesce(json_agg(it ORDER BY it.created_at), '[]') FROM ( \
                 SELECT chain_id AS session, created_at, last_used_at, expires_at, revoked_at, \
                     client_ip, user_agent \
                 FROM session.session WHERE account_id = a.id) it), \
             'mails', (SELECT coalesce(json_agg(it ORDER BY it.created_at), '[]') FROM ( \
                 SELECT to_address, template, created_at, sent_at \
                 FROM account.mail_job WHERE to_address = a.email) it), \
             'server_reports', (SELECT coalesce(json_agg(it ORDER BY it.created_at), '[]') FROM ( \
                 SELECT server_id, category, text, created_at \
                 FROM listing.server_report WHERE reporter_account_id = a.id) it), \
             'diagnostics', (SELECT coalesce(json_agg(it ORDER BY it.created_at), '[]') FROM ( \
                 SELECT id, bytes, files, has_dump, created_at \
                 FROM report.diagnostics WHERE account_id = a.id) it) \
         )::text AS data FROM account.account a WHERE a.email = $1::text::citext",
    )
    .bind(email)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let text: String = row.try_get("data")?;
    let data = serde_json::from_str(&text);
    let data = data.map_err(|error| sqlx_core::Error::Decode(error.into()))?;
    Ok(Some(data))
}

#[cfg(test)]
pub(crate) mod tests;
