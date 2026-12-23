//! Session context router: login, access tokens, refresh rotation and revoke.
//!
//! A login starts a chain of rows, one for each refresh token; a refresh uses up the newest one and
//! adds the next. A token that is used up and comes back was copied, so the whole chain is revoked
//! (services.md §3). The access token names the chain and is never stored.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use argon2::password_hash::rand_core::{OsRng, RngCore};
use axum::Router;
use axum::extract::rejection::JsonRejection;
use axum::extract::{ConnectInfo, DefaultBodyLimit, State};
use axum::http::{Extensions, HeaderMap, StatusCode, header};
use axum::middleware::map_response;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::post;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use sixm_security::services::api::{LoginRequest, RefreshRequest, TokensResponse};
use sixm_security::{
    AUTH_ARTIFACT_LIFETIME_SECS, KeyPurpose, SessionClaims, Validity, clock_skew_secs,
};
use sqlx_core::query::query;
use sqlx_core::row::Row;
use sqlx_core::transaction::Transaction;
use sqlx_postgres::Postgres;
use zeroize::Zeroizing;

use crate::account::{
    self, PasswordCheck, busy, email_is_valid, internal_error, json_error, json_rejection_error,
    no_store,
};
use crate::app::AppState;
use crate::mail::{self, Template};
use crate::rate_limit::{Limit, Limited};
use crate::{Error, Result};

/// Length of a refresh token before its base64url text.
const REFRESH_TOKEN_BYTES: usize = 32;
/// Lifetime of a refresh token (30 days).
const REFRESH_TTL_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// Longest user agent kept, in characters.
const MAX_USER_AGENT_CHARS: usize = 128;

pub(crate) fn router(max_auth_body_bytes: usize) -> Router<AppState> {
    Router::new()
        .route("/v1/sessions", post(login))
        .route("/v1/sessions/refresh", post(refresh))
        .route("/v1/sessions/revoke", post(revoke))
        .layer(DefaultBodyLimit::max(max_auth_body_bytes))
        .layer(map_response(no_store))
}

/// Why no token was given.
enum Refusal {
    /// The one answer for an unknown account, a wrong password, a locked and a disabled account.
    Credentials,
    EmailNotVerified,
    /// The refresh token is unknown, used up, revoked or expired.
    Token,
    Busy,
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
            Self::Credentials => json_error(StatusCode::UNAUTHORIZED, "invalid_credentials"),
            Self::EmailNotVerified => json_error(StatusCode::FORBIDDEN, "email_not_verified"),
            Self::Token => json_error(StatusCode::UNAUTHORIZED, "invalid_token"),
            Self::Busy => busy(),
            Self::Limited(limited) => limited.into_response(),
            Self::Failed(error) => {
                tracing::error!(event = "session_error", error = %error, "session request failed");
                internal_error()
            }
        }
    }
}

type Answer<T> = std::result::Result<T, Refusal>;
pub(crate) type Body<T> = std::result::Result<Json<T>, JsonRejection>;

/// What a row keeps about who asked.
pub(crate) struct Caller {
    /// The network it asked from.
    pub(crate) ip: Option<String>,
    user_agent: Option<String>,
}

impl Caller {
    pub(crate) fn new(extensions: &Extensions, headers: &HeaderMap) -> Self {
        let peer = extensions.get::<ConnectInfo<SocketAddr>>();
        let agent = headers.get(header::USER_AGENT);
        Self {
            ip: peer.map(|peer| truncated(peer.0.ip()).to_string()),
            user_agent: agent
                .and_then(|agent| agent.to_str().ok())
                .map(|agent| agent.chars().take(MAX_USER_AGENT_CHARS).collect()),
        }
    }
}

/// The network of an address: /24 for IPv4 and /64 for IPv6 (services.md §10).
fn truncated(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V4(ip) => Ipv4Addr::from_bits(ip.to_bits() & (u32::MAX << 8)).into(),
        IpAddr::V6(ip) => Ipv6Addr::from_bits(ip.to_bits() & (u128::MAX << 64)).into(),
    }
}

async fn login(
    State(state): State<AppState>,
    extensions: Extensions,
    headers: HeaderMap,
    request: Body<LoginRequest>,
) -> Response {
    let request = match request {
        Ok(Json(request)) => request,
        Err(rejection) => return json_rejection_error(&rejection),
    };
    // Known or not, an address has its limit, so the limit tells nothing.
    let address = request.email.to_lowercase();
    if let Err(limited) = state.limiter.take(Limit::LoginAccount, address) {
        return limited.into_response();
    }
    let caller = Caller::new(&extensions, &headers);
    match log_in(&state, &request.email, request.password.into(), &caller).await {
        Ok(tokens) => Json(tokens).into_response(),
        Err(refusal) => refusal.into_response(),
    }
}

/// The row of an account that asks to log in.
struct Account {
    id: String,
    password_hash: String,
    verified: bool,
    disabled: bool,
    locked_until_ms: Option<i64>,
    password_changed_ms: Option<i64>,
}

async fn find_account(state: &AppState, email: &str) -> Result<Option<Account>> {
    // PostgreSQL refuses some texts, a zero byte for one: no account has them.
    if !email_is_valid(email) {
        return Ok(None);
    }
    let row = query(
        "SELECT id::text, password_hash, email_verified_at IS NOT NULL AS verified, \
             disabled_at IS NOT NULL AS disabled, \
             (extract(epoch FROM locked_until) * 1000)::bigint AS locked_until_ms, \
             (extract(epoch FROM password_changed_at) * 1000)::bigint AS password_changed_ms \
         FROM account.account WHERE email = $1::text::citext",
    )
    .bind(email)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else { return Ok(None) };
    Ok(Some(Account {
        id: row.try_get("id")?,
        password_hash: row.try_get("password_hash")?,
        verified: row.try_get("verified")?,
        disabled: row.try_get("disabled")?,
        locked_until_ms: row.try_get("locked_until_ms")?,
        password_changed_ms: row.try_get("password_changed_ms")?,
    }))
}

async fn log_in(
    state: &AppState,
    email: &str,
    password: Zeroizing<String>,
    caller: &Caller,
) -> Answer<TokensResponse> {
    let account = find_account(state, email).await?;
    // An unknown account costs a hash as well, or the time would tell that it does not exist.
    let hash = account.as_ref().map_or_else(
        || state.password_params.dummy_hash(),
        |account| account.password_hash.clone(),
    );
    let check = check_password(state, password, hash).await?;
    let now_ms = state.clock.unix_ms();
    let account = account.ok_or(Refusal::Credentials)?;
    // While it is locked, not even the right password is confirmed, and a failure does not count:
    // the lock ends.
    if account::lockout_active(account.locked_until_ms, now_ms) {
        return Err(Refusal::Credentials);
    }
    let Some(check) = check else {
        // shortcut: this one write takes about a millisecond more than an unknown account does,
        // against some 50 ms of hashing; write a decoy row when that is measured from outside.
        let lockout = account::record_failed_attempt(&state.pool, &account.id, now_ms).await?;
        if lockout.locked_until_unix_ms.is_some() {
            tracing::warn!(event = "account_locked", account = %account.id, "too many failed logins");
        }
        return Err(Refusal::Credentials);
    };
    if account.disabled {
        return Err(Refusal::Credentials);
    }
    if !account.verified {
        account::verify_again(state, &account.id).await?;
        return Err(Refusal::EmailNotVerified);
    }
    if let PasswordCheck::Rehash(hash) = check {
        // Only over the hash that was checked: a reset may have set another password meanwhile.
        query(
            "UPDATE account.account SET password_hash = $2 \
             WHERE id = $1::text::uuid AND password_hash = $3",
        )
        .bind(&account.id)
        .bind(hash)
        .bind(&account.password_hash)
        .execute(&state.pool)
        .await?;
    }
    account::clear_failed_attempts(&state.pool, &account.id).await?;

    let mut tx = state.pool.begin().await?;
    // The password was reset while this one was checked: the one that was given is the old one.
    if lock_account(&mut tx, &account.id).await? != account.password_changed_ms {
        return Err(Refusal::Credentials);
    }
    let tokens = add_session(state, &mut tx, &account.id, None, caller).await?;
    tx.commit().await?;
    Ok(tokens)
}

/// `None` for a wrong password.
async fn check_password(
    state: &AppState,
    password: Zeroizing<String>,
    hash: String,
) -> Answer<Option<PasswordCheck>> {
    let params = state.password_params;
    let checked = state
        .hash_slots
        .run(move || account::verify_password(&password, &hash, &params))
        .await;
    match checked.ok_or(Refusal::Busy)? {
        Ok(check) => Ok(Some(check)),
        Err(Error::PasswordMismatch) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// The row a refresh token belongs to.
struct Rotated {
    id: String,
    chain: String,
}

/// Adds a row, a new chain when `after` is `None`, and makes its two tokens.
async fn add_session(
    state: &AppState,
    tx: &mut Transaction<'_, Postgres>,
    account: &str,
    after: Option<&Rotated>,
    caller: &Caller,
) -> Result<TokensResponse> {
    let mut secret = Zeroizing::new([0; REFRESH_TOKEN_BYTES]);
    OsRng.fill_bytes(secret.as_mut_slice());
    let now_ms = state.clock.unix_ms();
    let row = query(
        "INSERT INTO session.session (id, chain_id, account_id, refresh_hash, parent_id, \
             created_at, last_used_at, expires_at, client_ip, user_agent) \
         SELECT new.id, coalesce($1::text::uuid, new.id), $2::text::uuid, $3, $4::text::uuid, \
             to_timestamp($5::bigint / 1000.0), to_timestamp($5::bigint / 1000.0), \
             to_timestamp($6::bigint / 1000.0), $7::text::inet, $8 \
         FROM (SELECT gen_random_uuid() AS id) AS new RETURNING chain_id::text",
    )
    .bind(after.map(|row| row.chain.as_str()))
    .bind(account)
    .bind(Sha256::digest(secret.as_slice()).to_vec())
    .bind(after.map(|row| row.id.as_str()))
    .bind(now_ms)
    .bind(now_ms.saturating_add(REFRESH_TTL_MS))
    .bind(caller.ip.as_deref())
    .bind(caller.user_agent.as_deref())
    .fetch_one(&mut **tx)
    .await?;
    let chain: String = row.try_get("chain_id")?;

    let (kid, key) = state.keys.newest(KeyPurpose::Auth)?;
    let issued_at = unix_secs(now_ms);
    let expires_at = issued_at + AUTH_ARTIFACT_LIFETIME_SECS;
    let access = SessionClaims {
        kid,
        validity: Validity {
            issued_at,
            expires_at,
        },
        account: uuid_number(account)?,
        session: uuid_number(&chain)?,
    }
    .encode(&key);
    Ok(TokensResponse {
        access_token: URL_SAFE_NO_PAD.encode(access),
        access_expires_at: expires_at,
        access_expires_in: AUTH_ARTIFACT_LIFETIME_SECS,
        refresh_token: URL_SAFE_NO_PAD.encode(secret.as_slice()),
        refresh_expires_at: unix_secs(now_ms.saturating_add(REFRESH_TTL_MS)),
    })
}

pub(crate) fn unix_secs(unix_ms: i64) -> u64 {
    u64::try_from(unix_ms / 1000).unwrap_or(0)
}

/// The number a credential carries for a `uuid` that PostgreSQL wrote as text.
pub(crate) fn uuid_number(uuid: &str) -> Result<u128> {
    u128::from_str_radix(&uuid.replace('-', ""), 16)
        .map_err(|error| Error::Database(sqlx_core::Error::Decode(error.into())))
}

async fn refresh(
    State(state): State<AppState>,
    extensions: Extensions,
    headers: HeaderMap,
    request: Body<RefreshRequest>,
) -> Response {
    let token = match request {
        Ok(Json(request)) => Zeroizing::new(request.refresh_token),
        Err(rejection) => return json_rejection_error(&rejection),
    };
    let caller = Caller::new(&extensions, &headers);
    match rotate(&state, &token, &caller).await {
        Ok(tokens) => Json(tokens).into_response(),
        Err(refusal) => refusal.into_response(),
    }
}

async fn rotate(state: &AppState, token: &str, caller: &Caller) -> Answer<TokensResponse> {
    let Ok(secret) = URL_SAFE_NO_PAD.decode(token).map(Zeroizing::new) else {
        return Err(Refusal::Token);
    };
    let hash = Sha256::digest(secret.as_slice()).to_vec();
    let mut tx = state.pool.begin().await?;
    let row = query(
        "SELECT chain_id::text, account_id::text FROM session.session WHERE refresh_hash = $1",
    )
    .bind(&hash)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Refusal::Token)?;
    let chain: String = row.try_get("chain_id")?;
    lock_account(&mut tx, &row.try_get::<String, _>("account_id")?).await?;
    lock_chain(&mut tx, &chain).await?;
    let now_ms = state.clock.unix_ms();
    // Read after the lock: whoever had it may have used this token up.
    let row = query(
        "SELECT s.id::text, s.account_id::text, s.revoked_at IS NOT NULL AS used, \
             s.expires_at <= to_timestamp($2::bigint / 1000.0) AS expired, \
             a.disabled_at IS NOT NULL AS disabled \
         FROM session.session s JOIN account.account a ON a.id = s.account_id \
         WHERE s.refresh_hash = $1 FOR UPDATE OF s",
    )
    .bind(&hash)
    .bind(now_ms)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Refusal::Token)?;
    let (used, expired): (bool, bool) = (row.try_get("used")?, row.try_get("expired")?);
    let account: String = row.try_get("account_id")?;
    if used {
        let ended = revoke_chain(&mut tx, &chain, now_ms).await?;
        if ended > 0 {
            mail::enqueue(&mut tx, &account, Template::SessionReused, None, now_ms).await?;
        }
        tx.commit().await?;
        if ended > 0 {
            state.metrics.sessions_reused.add(1);
            tracing::warn!(
                event = "refresh_token_reused",
                account = %account,
                session = %chain,
                "a used refresh token came back; the session is revoked"
            );
        }
        return Err(Refusal::Token);
    }
    if expired || row.try_get("disabled")? {
        return Err(Refusal::Token);
    }
    let old = Rotated {
        id: row.try_get("id")?,
        chain,
    };
    // Before the token is used up: whoever is refused here can come back with it.
    state.limiter.take(Limit::Refresh, &old.chain)?;
    query(
        "UPDATE session.session SET revoked_at = to_timestamp($2::bigint / 1000.0), \
             last_used_at = to_timestamp($2::bigint / 1000.0) WHERE id = $1::text::uuid",
    )
    .bind(&old.id)
    .bind(now_ms)
    .execute(&mut *tx)
    .await?;
    let tokens = add_session(state, &mut tx, &account, Some(&old), caller).await?;
    tx.commit().await?;
    Ok(tokens)
}

/// Holds off a password reset until this transaction ends, and returns when the last one was, in ms.
///
/// A reset ends every session of the account, and it does not see one that is added next to it. It is
/// taken before [`lock_chain`], in the order the reset takes the two.
async fn lock_account(tx: &mut Transaction<'_, Postgres>, account: &str) -> Result<Option<i64>> {
    let row = query(
        "SELECT (extract(epoch FROM password_changed_at) * 1000)::bigint AS changed_ms \
         FROM account.account WHERE id = $1::text::uuid FOR SHARE",
    )
    .bind(account)
    .fetch_one(&mut **tx)
    .await?;
    Ok(row.try_get("changed_ms")?)
}

/// Ends every session of an account and returns how many there were. The caller has changed its row in this transaction, which waits
/// for whoever holds [`lock_account`].
pub(crate) async fn revoke_all(
    tx: &mut Transaction<'_, Postgres>,
    account: &str,
    now_ms: i64,
) -> Result<u64> {
    let done = query(
        "UPDATE session.session SET revoked_at = to_timestamp($2::bigint / 1000.0) \
         WHERE account_id = $1::text::uuid AND revoked_at IS NULL",
    )
    .bind(account)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    Ok(done.rows_affected())
}

/// Makes this the only transaction on the chain until it ends.
///
/// The lock of a row is not enough: a rotation adds a row that a revocation running next to it does
/// not see, and the copied session would live on.
async fn lock_chain(tx: &mut Transaction<'_, Postgres>, chain: &str) -> Result<()> {
    // Through `uuid`, so that each spelling of an id takes the same lock.
    query("SELECT pg_advisory_xact_lock(hashtextextended($1::text::uuid::text, 0))")
        .bind(chain)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Ends the chain and returns how many live rows it had. The caller holds [`lock_chain`].
async fn revoke_chain(tx: &mut Transaction<'_, Postgres>, chain: &str, now_ms: i64) -> Result<u64> {
    let done = query(
        "UPDATE session.session SET revoked_at = to_timestamp($2::bigint / 1000.0) \
         WHERE chain_id = $1::text::uuid AND revoked_at IS NULL",
    )
    .bind(chain)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    Ok(done.rows_affected())
}

async fn revoke(State(state): State<AppState>, headers: HeaderMap) -> Response {
    match end_session(&state, &headers).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(refusal) => refusal.into_response(),
    }
}

async fn end_session(state: &AppState, headers: &HeaderMap) -> Answer<()> {
    let claims = bearer(state, headers).ok_or(Refusal::Token)?;
    state
        .limiter
        .take(Limit::Revoke, claims.account.to_le_bytes())?;
    let chain = format!("{:032x}", claims.session);
    let mut tx = state.pool.begin().await?;
    lock_chain(&mut tx, &chain).await?;
    revoke_chain(&mut tx, &chain, state.clock.unix_ms()).await?;
    tx.commit().await?;
    Ok(())
}

/// Reads the access token of a request, if this instance signed it and it is still valid.
pub(crate) fn bearer(state: &AppState, headers: &HeaderMap) -> Option<SessionClaims> {
    let token = URL_SAFE_NO_PAD.decode(bearer_text(headers)?).ok()?;
    let keys = state.keys.key_list().key_set().ok()?;
    let now = unix_secs(state.clock.unix_ms());
    let skew = clock_skew_secs(AUTH_ARTIFACT_LIFETIME_SECS);
    SessionClaims::verify(&token, &keys, now, skew).ok()
}

/// What an account may do now, whatever its access token says.
pub(crate) enum Standing {
    /// The session was revoked, or the account is disabled or gone.
    Ended,
    EmailNotVerified,
    Good,
}

/// Asks the database: an access token outlives a logout by up to 15 minutes.
pub(crate) async fn standing(state: &AppState, session: &SessionClaims) -> Result<Standing> {
    let row = query(
        "SELECT a.email_verified_at IS NOT NULL AS verified FROM account.account a \
         WHERE a.id = $1::text::uuid AND a.disabled_at IS NULL AND EXISTS ( \
             SELECT FROM session.session s WHERE s.chain_id = $2::text::uuid \
                 AND s.account_id = a.id AND s.revoked_at IS NULL)",
    )
    .bind(format!("{:032x}", session.account))
    .bind(format!("{:032x}", session.session))
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Ok(Standing::Ended);
    };
    Ok(match row.try_get("verified")? {
        true => Standing::Good,
        false => Standing::EmailNotVerified,
    })
}

/// The credential in `Authorization: Bearer <credential>`.
pub(crate) fn bearer_text(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, credential) = value.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then_some(credential)
}

#[cfg(test)]
mod tests;
