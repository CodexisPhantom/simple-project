//! Join tickets: how a player shows a server which account it is.
//!
//! The launcher asks for one before each join. It is for one server key, and any server may have
//! one: the player is asked who they are, not the server (ADR-0041). The server checks tickets alone
//! and never asks (services.md §4).

use argon2::password_hash::rand_core::{OsRng, RngCore};
use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::map_response;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::post;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Serialize;
use sixm_security::key::PUBLIC_KEY_LEN;
use sixm_security::services::api::{TicketRequest, TicketResponse};
use sixm_security::{SessionClaims, TicketClaims, Validity};
use sqlx_core::query::query;
use sqlx_core::row::Row;

use crate::account::{internal_error, invalid_fields, json_error, json_rejection_error, no_store};
use crate::app::AppState;
use crate::listing::public_key;
use crate::rate_limit::Limit;
use crate::session::{Body, Standing, bearer, standing, unix_secs};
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
    /// The server had this many players, all it takes, at its last heartbeat.
    ServerFull(u16),
}

impl Reason {
    /// The code in the answer.
    fn code(self) -> &'static str {
        match self {
            Self::SessionEnded => "invalid_token",
            Self::EmailNotVerified => "email_not_verified",
            Self::ServerFull(_) => "server_full",
        }
    }
}

enum Refusal {
    Gate(Reason),
    Failed(Error),
}

impl From<Reason> for Refusal {
    fn from(reason: Reason) -> Self {
        Self::Gate(reason)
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
        let reason = match self {
            Self::Gate(reason) => reason,
            Self::Failed(error) => {
                tracing::error!(event = "ticket_error", error = %error, "ticket request failed");
                return internal_error();
            }
        };
        tracing::info!(
            event = "ticket_refused",
            account = %format_args!("{:032x}", session.account),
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
    max_players: u16,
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
        Err(refusal) => {
            if let Refusal::Gate(reason) = &refusal {
                state.metrics.ticket_refused(reason.code());
            }
            refusal.answer(&session)
        }
    }
}

/// Whether this player may have a ticket for this server now.
async fn admit(
    state: &AppState,
    session: &SessionClaims,
    server_key: &[u8; PUBLIC_KEY_LEN],
) -> std::result::Result<(), Refusal> {
    match standing(state, session).await? {
        Standing::Ended => return Err(Reason::SessionEnded.into()),
        Standing::EmailNotVerified => return Err(Reason::EmailNotVerified.into()),
        Standing::Good => {}
    }

    // Any server may take accounts, whether it is on the list or not. One that is off the list sends
    // no heartbeats: its old count says nothing.
    let row = query(
        "SELECT players_online, max_players FROM listing.server WHERE public_key = $1 AND listed",
    )
    .bind(server_key.to_vec())
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else { return Ok(()) };
    let max_players = row.try_get::<i32, _>("max_players")?;
    if row.try_get::<i32, _>("players_online")? < max_players {
        return Ok(());
    }
    let max_players = u16::try_from(max_players).unwrap_or(u16::MAX);
    Err(Reason::ServerFull(max_players).into())
}

fn sign_ticket(
    state: &AppState,
    session: &SessionClaims,
    server_key: [u8; PUBLIC_KEY_LEN],
) -> Result<TicketResponse> {
    let mut nonce = [0; 16];
    OsRng.fill_bytes(&mut nonce);
    let (kid, key) = state.keys.newest()?;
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
