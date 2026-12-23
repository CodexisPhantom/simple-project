//! Join tickets, and the license gate in front of them.
//!
//! The launcher asks for a ticket before each join. It is for one server key, and a key without an
//! active license gets none, so this is where a revoked license takes effect: the server itself
//! checks tickets alone and never asks (services.md §4).

use argon2::password_hash::rand_core::{OsRng, RngCore};
use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::map_response;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::post;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use sixm_security::key::PUBLIC_KEY_LEN;
use sixm_security::listing::LicenseState;
use sixm_security::{KeyPurpose, SessionClaims, TicketClaims, Validity};
use sqlx_core::query::query;
use sqlx_core::row::Row;

use crate::account::{internal_error, invalid_fields, json_error, json_rejection_error, no_store};
use crate::app::AppState;
use crate::license::public_key;
use crate::listing::{License, license_columns};
use crate::rate_limit::Limit;
use crate::session::{Body, bearer, unix_secs};
use crate::{Error, Result};

/// Lifetime of a join ticket (security.md §7.2).
const TICKET_TTL_SECS: u64 = 60;

pub(crate) fn router(max_auth_body_bytes: usize) -> Router<AppState> {
    Router::new()
        .route("/v1/join-tickets", post(join_ticket))
        .layer(DefaultBodyLimit::max(max_auth_body_bytes))
        .layer(map_response(no_store))
}

/// Why no ticket was given.
#[derive(Clone, Copy, Debug)]
enum Reason {
    /// The session was revoked, or the account is disabled or gone.
    SessionEnded,
    EmailNotVerified,
    /// No license has the key of this server.
    NoLicense,
    LicenseRevoked,
    LicenseExpired,
    /// The server had this many players, its cap, at its last heartbeat.
    ServerFull(u32),
}

impl Reason {
    /// The code in the answer.
    fn code(self) -> &'static str {
        match self {
            Self::SessionEnded => "invalid_token",
            Self::EmailNotVerified => "email_not_verified",
            Self::NoLicense => "server_not_licensed",
            Self::LicenseRevoked => "license_revoked",
            Self::LicenseExpired => "license_expired",
            Self::ServerFull(_) => "server_full",
        }
    }
}

enum Refusal {
    Gate {
        reason: Reason,
        license: Option<String>,
    },
    Failed(Error),
}

impl From<Reason> for Refusal {
    fn from(reason: Reason) -> Self {
        Self::Gate {
            reason,
            license: None,
        }
    }
}

impl<E: Into<Error>> From<E> for Refusal {
    fn from(error: E) -> Self {
        Self::Failed(error.into())
    }
}

impl Refusal {
    /// Writes the one log line of the refusal and makes its answer.
    fn answer(self, session: &SessionClaims) -> Response {
        let (reason, license) = match self {
            Self::Gate { reason, license } => (reason, license),
            Self::Failed(error) => {
                tracing::error!(event = "ticket_error", error = %error, "ticket request failed");
                return internal_error();
            }
        };
        tracing::info!(
            event = "ticket_refused",
            account = %format_args!("{:032x}", session.account),
            license = license.as_deref().unwrap_or("none"),
            reason = ?reason,
            "no join ticket"
        );
        match reason {
            Reason::SessionEnded => json_error(StatusCode::UNAUTHORIZED, reason.code()),
            Reason::ServerFull(max_players) => {
                let body = FullResponse {
                    error: reason.code(),
                    max_players,
                };
                (StatusCode::CONFLICT, Json(body)).into_response()
            }
            _ => json_error(StatusCode::FORBIDDEN, reason.code()),
        }
    }
}

#[derive(Serialize)]
struct FullResponse {
    error: &'static str,
    max_players: u32,
}

#[derive(Deserialize)]
struct TicketRequest {
    /// The public key of the server, in unpadded base64url.
    server_key: String,
}

#[derive(Serialize)]
struct TicketResponse {
    /// Unpadded base64url.
    ticket: String,
    /// In Unix seconds.
    expires_at: u64,
}

async fn join_ticket(
    State(state): State<AppState>,
    headers: HeaderMap,
    request: Body<TicketRequest>,
) -> Response {
    let Some(session) = bearer(&state, &headers) else {
        return json_error(StatusCode::UNAUTHORIZED, "invalid_token");
    };
    let account = session.account.to_le_bytes();
    if let Err(limited) = state.limiter.take(Limit::TicketAccount, account) {
        return limited.into_response();
    }
    let request = match request {
        Ok(Json(request)) => request,
        Err(rejection) => return json_rejection_error(&rejection),
    };
    // It refuses the all-zero key too, so no ticket fits every server.
    let Some(server_key) = public_key(&request.server_key) else {
        return invalid_fields(vec!["server_key"]);
    };
    match admit(&state, &session, &server_key).await {
        Ok(()) => match sign_ticket(&state, &session, server_key) {
            Ok(ticket) => Json(ticket).into_response(),
            Err(error) => Refusal::Failed(error).answer(&session),
        },
        Err(refusal) => refusal.answer(&session),
    }
}

/// Whether this player may have a ticket for this server now.
async fn admit(
    state: &AppState,
    session: &SessionClaims,
    server_key: &[u8; PUBLIC_KEY_LEN],
) -> std::result::Result<(), Refusal> {
    // The access token outlives a logout by up to 15 minutes; a ticket must not.
    let row = query(
        "SELECT a.email_verified_at IS NOT NULL AS verified FROM account.account a \
         WHERE a.id = $1::text::uuid AND a.disabled_at IS NULL AND EXISTS ( \
             SELECT FROM session.session s WHERE s.chain_id = $2::text::uuid \
                 AND s.account_id = a.id AND s.revoked_at IS NULL)",
    )
    .bind(format!("{:032x}", session.account))
    .bind(format!("{:032x}", session.session))
    .fetch_optional(&state.pool)
    .await?
    .ok_or(Reason::SessionEnded)?;
    if !row.try_get::<bool, _>("verified")? {
        return Err(Reason::EmailNotVerified.into());
    }

    // The key before a rotation counts for its last seven days, but the license that has the key now
    // comes first. A server that is off the list sends no heartbeats: its old count says nothing.
    let row = query(concat!(
        "SELECT l.id::text, coalesce(s.players_online, 0) AS players_online, ",
        license_columns!("$1"),
        " FROM license.license l LEFT JOIN listing.server s ON s.id = l.id AND s.listed \
         WHERE l.server_key = $1 OR (l.previous_key = $1 \
             AND l.previous_until > to_timestamp($2::bigint / 1000.0)) \
         ORDER BY (l.server_key = $1) DESC NULLS LAST LIMIT 1"
    ))
    .bind(server_key.to_vec())
    .bind(state.clock.unix_ms())
    .fetch_optional(&state.pool)
    .await?
    .ok_or(Reason::NoLicense)?;
    let license = License::new(&row)?;
    let players_online = u32::try_from(row.try_get::<i32, _>("players_online")?).unwrap_or(0);
    let reason = match license.state {
        LicenseState::Revoked => Reason::LicenseRevoked,
        LicenseState::Expired => Reason::LicenseExpired,
        LicenseState::Active
            if license.max_players != 0 && players_online >= license.max_players =>
        {
            Reason::ServerFull(license.max_players)
        }
        LicenseState::Active => return Ok(()),
    };
    Err(Refusal::Gate {
        reason,
        license: Some(row.try_get("id")?),
    })
}

fn sign_ticket(
    state: &AppState,
    session: &SessionClaims,
    server_key: [u8; PUBLIC_KEY_LEN],
) -> Result<TicketResponse> {
    let mut nonce = [0; 16];
    OsRng.fill_bytes(&mut nonce);
    let (kid, key) = state.keys.newest(KeyPurpose::Auth)?;
    let issued_at = unix_secs(state.clock.unix_ms());
    let expires_at = issued_at + TICKET_TTL_SECS;
    let ticket = TicketClaims {
        kid,
        validity: Validity {
            issued_at,
            expires_at,
        },
        nonce: u128::from_le_bytes(nonce),
        account: session.account,
        session: session.session,
        server_key,
    }
    .encode(&key);
    Ok(TicketResponse {
        ticket: URL_SAFE_NO_PAD.encode(ticket),
        expires_at,
    })
}

#[cfg(test)]
mod tests;
