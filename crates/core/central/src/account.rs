//! Account context router: registration, credentials and lockout bookkeeping.
//!
//! `POST /v1/accounts` validates the registration shape, hashes the password
//! with argon2id through the shared `2 x cores` semaphore, inserts the account
//! unverified plus a `mail_job` row, and returns the same `202` for a new and
//! an already-registered address (services.md §3, §8; ADR-0008). Two secrets go to
//! the mailbox: one confirms the address, one sets a new password.

use argon2::password_hash::rand_core::{OsRng, RngCore};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Version};
use axum::Router;
use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::map_response;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{delete, post};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx_core::row::Row;
use sqlx_core::transaction::Transaction;
use sqlx_postgres::{PgPool, Postgres};
use zeroize::Zeroizing;

use crate::app::AppState;
use crate::config::{Config, decode_hex_key};
use crate::mail::{self, Template};
use crate::rate_limit::{Limit, asking};
use crate::retention::ACCOUNT_MS;
use crate::session::{self, Body, unix_secs};
use crate::{Error, Result};

/// Minimum accepted password length in bytes.
pub(crate) const MIN_PASSWORD_BYTES: usize = 8;
/// Maximum accepted password length in bytes.
pub(crate) const MAX_PASSWORD_BYTES: usize = 128;
/// Maximum accepted email address length in bytes.
pub(crate) const MAX_EMAIL_BYTES: usize = 254;
/// Maximum display name length in characters.
pub(crate) const MAX_DISPLAY_NAME_CHARS: usize = 32;
/// Consecutive failures before the account is locked (services.md §8).
pub(crate) const MAX_FAILED_ATTEMPTS: i16 = 10;
/// First lockout duration after ten consecutive failures (15 minutes).
pub(crate) const LOCKOUT_BASE_MS: i64 = 15 * 60 * 1000;
/// Upper bound on a lockout (24 hours).
pub(crate) const LOCKOUT_CAP_MS: i64 = 24 * 60 * 60 * 1000;
/// Lifetime of an email verification secret (24 hours).
pub(crate) const VERIFICATION_TTL_MS: i64 = 24 * 60 * 60 * 1000;
/// Lifetime of a password reset secret (30 minutes).
pub(crate) const RESET_TTL_MS: i64 = 30 * 60 * 1000;
/// Time between two verification mails that a login asks for (1 hour).
const VERIFY_AGAIN_MS: i64 = 60 * 60 * 1000;

/// Argon2id parameters derived from [`Config`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PasswordParams {
    /// Memory cost in KiB.
    pub memory_kib: u32,
    /// Time cost in iterations.
    pub iterations: u32,
    /// Parallelism in lanes.
    pub parallelism: u32,
}

impl Default for PasswordParams {
    fn default() -> Self {
        Self::from_config(&Config::default())
    }
}

impl PasswordParams {
    /// Read the configured argon2id parameters (services.md §3, §6 row 7).
    pub(crate) fn from_config(config: &Config) -> Self {
        Self {
            memory_kib: config.argon2_memory_kib,
            iterations: config.argon2_iterations,
            parallelism: config.argon2_parallelism,
        }
    }

    fn argon2(self) -> Result<Argon2<'static>> {
        let params = argon2::Params::new(self.memory_kib, self.iterations, self.parallelism, None)
            .map_err(|error| Error::PasswordHash(error.to_string()))?;
        Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
    }

    /// A PHC string no password matches, that takes as long to check as a real one.
    pub(crate) fn dummy_hash(self) -> String {
        let (salt, hash) = ("A".repeat(22), "A".repeat(43));
        let Self {
            memory_kib,
            iterations,
            parallelism,
        } = self;
        format!("$argon2id$v=19$m={memory_kib},t={iterations},p={parallelism}${salt}${hash}")
    }
}

/// Outcome of checking a password against a stored PHC string.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PasswordCheck {
    /// The password matches and the stored parameters are current.
    Verified,
    /// The password matches, but the stored hash should be replaced with this one.
    Rehash(String),
}

/// Hash `password` as an argon2id PHC string with `params`.
pub(crate) fn hash_password(password: &str, params: &PasswordParams) -> Result<String> {
    let argon2 = params.argon2()?;
    let salt = SaltString::generate(&mut OsRng);
    let hash = argon2
        .hash_password(password.as_bytes(), &salt)
        .map_err(|error| Error::PasswordHash(error.to_string()))?;
    Ok(hash.to_string())
}

/// Verify `password` against a self-describing PHC string.
///
/// The stored hash's own parameters drive verification. When the password
/// matches but the stored parameters differ from `current`, the returned
/// `Rehash` carries a fresh hash made with `current` so the login path can
/// persist it without a migration (services.md §3).
pub(crate) fn verify_password(
    password: &str,
    stored_hash: &str,
    current: &PasswordParams,
) -> Result<PasswordCheck> {
    let parsed =
        PasswordHash::new(stored_hash).map_err(|error| Error::PasswordHash(error.to_string()))?;
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .map_err(|error| match error {
            argon2::password_hash::Error::Password => Error::PasswordMismatch,
            other => Error::PasswordHash(other.to_string()),
        })?;
    if hash_matches_params(&parsed, current)? {
        Ok(PasswordCheck::Verified)
    } else {
        Ok(PasswordCheck::Rehash(hash_password(password, current)?))
    }
}

fn hash_matches_params(hash: &PasswordHash<'_>, current: &PasswordParams) -> Result<bool> {
    if hash.algorithm.as_str() != argon2::ARGON2ID_IDENT.as_str()
        || hash.version != Some(u32::from(Version::V0x13))
    {
        return Ok(false);
    }
    let stored =
        argon2::Params::try_from(hash).map_err(|error| Error::PasswordHash(error.to_string()))?;
    Ok(stored.m_cost() == current.memory_kib
        && stored.t_cost() == current.iterations
        && stored.p_cost() == current.parallelism)
}

/// Account lockout fields after a failed attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LockoutState {
    /// Consecutive failed attempts.
    pub failed_attempts: i16,
    /// When the lockout ends, as Unix milliseconds, or `None` while unlocked.
    pub locked_until_unix_ms: Option<i64>,
}

/// Compute the next `failed_attempts` / `locked_until` state after one failure.
pub(crate) fn next_failed_attempt(failed_attempts: i16, now_unix_ms: i64) -> LockoutState {
    let failed_attempts = failed_attempts.saturating_add(1);
    let locked_until_unix_ms = if failed_attempts >= MAX_FAILED_ATTEMPTS {
        let excess =
            u32::from(u16::try_from(failed_attempts - MAX_FAILED_ATTEMPTS).unwrap_or(u16::MAX));
        let factor = 1i64.checked_shl(excess.min(16)).unwrap_or(i64::MAX);
        let duration_ms = LOCKOUT_BASE_MS.saturating_mul(factor).min(LOCKOUT_CAP_MS);
        Some(now_unix_ms.saturating_add(duration_ms))
    } else {
        None
    };
    LockoutState {
        failed_attempts,
        locked_until_unix_ms,
    }
}

/// Whether `locked_until_unix_ms` is still in the future at `now_unix_ms`.
pub(crate) fn lockout_active(locked_until_unix_ms: Option<i64>, now_unix_ms: i64) -> bool {
    locked_until_unix_ms.is_some_and(|until| until > now_unix_ms)
}

/// Record one failed attempt for `account_id`, locking after ten in a row.
pub(crate) async fn record_failed_attempt(
    pool: &PgPool,
    account_id: &str,
    now_unix_ms: i64,
) -> Result<LockoutState> {
    let mut tx = pool.begin().await?;
    let row = sqlx_core::query::query(
        "SELECT failed_attempts FROM account.account \
         WHERE id = ($1::text)::uuid FOR UPDATE",
    )
    .bind(account_id)
    .fetch_one(&mut *tx)
    .await?;
    let failed_attempts: i16 = row.try_get("failed_attempts")?;
    let next = next_failed_attempt(failed_attempts, now_unix_ms);
    sqlx_core::query::query(
        "UPDATE account.account \
         SET failed_attempts = $2, \
             locked_until = CASE WHEN $3::bigint IS NULL THEN NULL \
                 ELSE to_timestamp(($3::bigint)::double precision / 1000.0) END \
         WHERE id = ($1::text)::uuid",
    )
    .bind(account_id)
    .bind(next.failed_attempts)
    .bind(next.locked_until_unix_ms)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(next)
}

/// Reset `failed_attempts` and `locked_until` after a successful login.
pub(crate) async fn clear_failed_attempts(pool: &PgPool, account_id: &str) -> Result<()> {
    sqlx_core::query::query(
        "UPDATE account.account \
         SET failed_attempts = 0, locked_until = NULL \
         WHERE id = ($1::text)::uuid",
    )
    .bind(account_id)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Deserialize)]
struct RegisterRequest {
    email: String,
    password: String,
    display_name: String,
}

#[derive(Serialize)]
struct AcceptedResponse {
    status: &'static str,
}

#[derive(Serialize)]
struct InvalidFieldsResponse {
    error: &'static str,
    fields: Vec<&'static str>,
}

#[derive(Serialize)]
struct ErrorResponse {
    error: &'static str,
}

pub(crate) fn router(max_auth_body_bytes: usize) -> Router<AppState> {
    Router::new()
        .route("/v1/accounts", post(register))
        .route("/v1/account", delete(delete_account))
        .route("/v1/accounts/verify", post(verify))
        .route("/v1/accounts/password-resets", post(ask_reset))
        .route("/v1/accounts/password-resets/{secret}", post(reset))
        .layer(DefaultBodyLimit::max(max_auth_body_bytes))
        .layer(map_response(no_store))
}

pub(crate) async fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn register(
    State(state): State<AppState>,
    request: std::result::Result<Json<RegisterRequest>, JsonRejection>,
) -> Response {
    let Json(RegisterRequest {
        email,
        password,
        display_name,
    }) = match request {
        Ok(json) => json,
        Err(rejection) => return json_rejection_error(&rejection),
    };
    let password = Zeroizing::new(password);
    let fields = invalid_registration_fields(&email, &password, &display_name);
    if !fields.is_empty() {
        return invalid_fields(fields);
    }
    let params = state.password_params;
    let hashed = state
        .hash_slots
        .run(move || hash_password(&password, &params))
        .await;
    let password_hash = match hashed {
        Some(Ok(hash)) => hash,
        None => return busy(),
        Some(Err(error)) => {
            tracing::error!(event = "account_error", error = %error, "password hashing failed");
            return internal_error();
        }
    };
    match store_registration(&state, &email, &display_name, &password_hash).await {
        Ok(()) => (
            StatusCode::ACCEPTED,
            Json(AcceptedResponse { status: "accepted" }),
        )
            .into_response(),
        Err(error) => {
            tracing::error!(event = "account_error", error = %error, "account registration failed");
            internal_error()
        }
    }
}

fn invalid_registration_fields(
    email: &str,
    password: &Zeroizing<String>,
    display_name: &str,
) -> Vec<&'static str> {
    let mut fields = Vec::new();
    if !email_is_valid(email) {
        fields.push("email");
    }
    if !password_is_valid(password.as_str()) {
        fields.push("password");
    }
    if !display_name_is_valid(display_name) {
        fields.push("display_name");
    }
    fields
}

pub(crate) fn json_rejection_error(rejection: &JsonRejection) -> Response {
    let (status, error) = match rejection.status() {
        StatusCode::PAYLOAD_TOO_LARGE => (StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large"),
        StatusCode::UNPROCESSABLE_ENTITY => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_request"),
        _ => (StatusCode::BAD_REQUEST, "invalid_request"),
    };
    json_error(status, error)
}

pub(crate) fn json_error(status: StatusCode, error: &'static str) -> Response {
    (status, Json(ErrorResponse { error })).into_response()
}

async fn store_registration(
    state: &AppState,
    email: &str,
    display_name: &str,
    password_hash: &str,
) -> Result<()> {
    let mut tx = state.pool.begin().await?;
    let inserted = sqlx_core::query::query(
        "INSERT INTO account.account (email, password_hash, display_name) \
         VALUES ($1, $2, $3) ON CONFLICT (email) DO NOTHING RETURNING id::text",
    )
    .bind(email)
    .bind(password_hash)
    .bind(display_name)
    .fetch_optional(&mut *tx)
    .await?;
    let now_ms = state.clock.unix_ms();
    if let Some(row) = inserted {
        let account: String = row.try_get("id")?;
        let secret = add_secret(&mut tx, Secret::Verification, &account, now_ms).await?;
        mail::enqueue(
            &mut tx,
            &account,
            Template::VerifyEmail,
            Some(&secret),
            now_ms,
        )
        .await?;
    } else {
        let row = sqlx_core::query::query("SELECT id::text FROM account.account WHERE email = $1")
            .bind(email)
            .fetch_one(&mut *tx)
            .await?;
        let account: String = row.try_get("id")?;
        mail::enqueue(&mut tx, &account, Template::AlreadyRegistered, None, now_ms).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// The two secrets that go to a mailbox. Each has a table, and the two are alike.
#[derive(Clone, Copy)]
enum Secret {
    Verification,
    Reset,
}

/// Makes a secret for the account, keeps its hash and returns it as hex.
async fn add_secret(
    tx: &mut Transaction<'_, Postgres>,
    kind: Secret,
    account: &str,
    now_ms: i64,
) -> Result<Zeroizing<String>> {
    let mut secret = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(secret.as_mut_slice());
    let (sql, ttl_ms) = match kind {
        Secret::Verification => (
            "INSERT INTO account.email_verification (account_id, secret_hash, created_at, expires_at) \
             VALUES ($1::text::uuid, $2, to_timestamp($3::bigint / 1000.0), \
                 to_timestamp($4::bigint / 1000.0))",
            VERIFICATION_TTL_MS,
        ),
        Secret::Reset => (
            "INSERT INTO account.password_reset (account_id, secret_hash, created_at, expires_at) \
             VALUES ($1::text::uuid, $2, to_timestamp($3::bigint / 1000.0), \
                 to_timestamp($4::bigint / 1000.0))",
            RESET_TTL_MS,
        ),
    };
    sqlx_core::query::query(sql)
        .bind(account)
        .bind(Sha256::digest(secret.as_slice()).to_vec())
        .bind(now_ms)
        .bind(now_ms.saturating_add(ttl_ms))
        .execute(&mut **tx)
        .await?;
    Ok(Zeroizing::new(hex_encode(secret.as_slice())))
}

/// The hash of a secret as it came back, or `None` if it cannot be one.
fn secret_hash(text: &str) -> Option<Vec<u8>> {
    let secret = decode_hex_key(text).ok()?;
    Some(Sha256::digest(secret.as_slice()).to_vec())
}

/// Sends another verification mail for a login with an unverified address, once an hour.
pub(crate) async fn verify_again(state: &AppState, account: &str) -> Result<()> {
    let now_ms = state.clock.unix_ms();
    let mut tx = state.pool.begin().await?;
    // With the lock, two logins at the same time send one mail. The second looks in a statement of its
    // own, because one that waits for a lock still sees the tables as they were before.
    sqlx_core::query::query(
        "SELECT FROM account.account WHERE id = $1::text::uuid FOR NO KEY UPDATE",
    )
    .bind(account)
    .execute(&mut *tx)
    .await?;
    let recent = sqlx_core::query::query(
        "SELECT FROM account.email_verification WHERE account_id = $1::text::uuid \
             AND created_at > to_timestamp($2::bigint / 1000.0) LIMIT 1",
    )
    .bind(account)
    .bind(now_ms.saturating_sub(VERIFY_AGAIN_MS))
    .fetch_optional(&mut *tx)
    .await?;
    if recent.is_none() {
        let secret = add_secret(&mut tx, Secret::Verification, account, now_ms).await?;
        mail::enqueue(
            &mut tx,
            account,
            Template::VerifyEmail,
            Some(&secret),
            now_ms,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

#[derive(Deserialize)]
struct VerifyRequest {
    /// As the mail has it.
    secret: String,
}

async fn verify(State(state): State<AppState>, request: Body<VerifyRequest>) -> Response {
    let secret = match request {
        Ok(Json(request)) => Zeroizing::new(request.secret),
        Err(rejection) => return json_rejection_error(&rejection),
    };
    match confirm_email(&state, &secret).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => json_error(StatusCode::BAD_REQUEST, "invalid_secret"),
        Err(error) => failed(&error, "verification failed"),
    }
}

fn failed(error: &Error, message: &'static str) -> Response {
    tracing::error!(event = "account_error", error = %error, "{message}");
    internal_error()
}

/// `false` for a secret that is unknown, used or too old.
async fn confirm_email(state: &AppState, secret: &str) -> Result<bool> {
    let Some(hash) = secret_hash(secret) else {
        return Ok(false);
    };
    let done = sqlx_core::query::query(
        "WITH used AS (UPDATE account.email_verification \
             SET consumed_at = to_timestamp($2::bigint / 1000.0) \
             WHERE secret_hash = $1 AND consumed_at IS NULL \
                 AND expires_at > to_timestamp($2::bigint / 1000.0) RETURNING account_id) \
         UPDATE account.account a SET email_verified_at = \
             coalesce(a.email_verified_at, to_timestamp($2::bigint / 1000.0)) \
         FROM used WHERE a.id = used.account_id",
    )
    .bind(hash)
    .bind(state.clock.unix_ms())
    .execute(&state.pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

#[derive(Deserialize)]
struct ResetMailRequest {
    email: String,
}

/// Always `202`, and always at once: neither the answer nor its time tells whether the address has an
/// account, or that it asked too often (services.md §8).
async fn ask_reset(
    State(state): State<AppState>,
    extensions: Extensions,
    request: Body<ResetMailRequest>,
) -> Response {
    let email = match request {
        Ok(Json(request)) => request.email.to_lowercase(),
        Err(rejection) => return json_rejection_error(&rejection),
    };
    let limits = [
        state.limiter.take(Limit::ResetAddress, asking(&extensions)),
        state.limiter.take(Limit::ResetAccount, &email),
    ];
    if limits.iter().any(std::result::Result::is_err) {
        tracing::info!(event = "reset_limited", "a password reset sent no mail");
    } else {
        tokio::spawn(async move {
            if let Err(error) = mail_reset(&state, &email).await {
                tracing::error!(event = "account_error", error = %error, "reset mail failed");
            }
        });
    }
    let accepted = AcceptedResponse { status: "accepted" };
    (StatusCode::ACCEPTED, Json(accepted)).into_response()
}

/// Writes the mail with the secret, if the address has an account.
async fn mail_reset(state: &AppState, email: &str) -> Result<()> {
    if !email_is_valid(email) {
        return Ok(());
    }
    let mut tx = state.pool.begin().await?;
    let row = sqlx_core::query::query(
        "SELECT id::text FROM account.account \
         WHERE email = $1::text::citext AND disabled_at IS NULL",
    )
    .bind(email)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else { return Ok(()) };
    let account: String = row.try_get("id")?;
    let now_ms = state.clock.unix_ms();
    let secret = add_secret(&mut tx, Secret::Reset, &account, now_ms).await?;
    mail::enqueue(
        &mut tx,
        &account,
        Template::PasswordReset,
        Some(&secret),
        now_ms,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Deserialize)]
struct ResetRequest {
    password: String,
}

async fn reset(
    State(state): State<AppState>,
    Path(secret): Path<String>,
    request: Body<ResetRequest>,
) -> Response {
    let password = match request {
        Ok(Json(request)) => Zeroizing::new(request.password),
        Err(rejection) => return json_rejection_error(&rejection),
    };
    if !password_is_valid(&password) {
        return invalid_fields(vec!["password"]);
    }
    let invalid = || json_error(StatusCode::BAD_REQUEST, "invalid_secret");
    let Some(secret) = secret_hash(&secret) else {
        return invalid();
    };
    // Looked at before the hash, or anybody could keep the slots busy; used up after it.
    match reset_is_open(&state, &secret).await {
        Ok(true) => {}
        Ok(false) => return invalid(),
        Err(error) => return failed(&error, "reset failed"),
    }
    let params = state.password_params;
    let hashed = state
        .hash_slots
        .run(move || hash_password(&password, &params))
        .await;
    let hash = match hashed {
        Some(Ok(hash)) => hash,
        None => return busy(),
        Some(Err(error)) => return failed(&error, "password hashing failed"),
    };
    match change_password(&state, &secret, &hash).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => invalid(),
        Err(error) => failed(&error, "reset failed"),
    }
}

async fn reset_is_open(state: &AppState, secret_hash: &[u8]) -> Result<bool> {
    let row = sqlx_core::query::query(
        "SELECT FROM account.password_reset WHERE secret_hash = $1 AND consumed_at IS NULL \
             AND expires_at > to_timestamp($2::bigint / 1000.0)",
    )
    .bind(secret_hash)
    .bind(state.clock.unix_ms())
    .fetch_optional(&state.pool)
    .await?;
    Ok(row.is_some())
}

/// Uses up the secret, sets the password, ends the lock and every session, and tells the owner.
/// `false` if the secret is no longer good.
async fn change_password(state: &AppState, secret_hash: &[u8], hash: &str) -> Result<bool> {
    let now_ms = state.clock.unix_ms();
    let mut tx = state.pool.begin().await?;
    let row = sqlx_core::query::query(
        "WITH used AS (UPDATE account.password_reset \
             SET consumed_at = to_timestamp($2::bigint / 1000.0) \
             WHERE secret_hash = $1 AND consumed_at IS NULL \
                 AND expires_at > to_timestamp($2::bigint / 1000.0) RETURNING account_id) \
         UPDATE account.account a SET password_hash = $3, failed_attempts = 0, \
             locked_until = NULL, password_changed_at = to_timestamp($2::bigint / 1000.0) \
         FROM used WHERE a.id = used.account_id AND a.disabled_at IS NULL RETURNING a.id::text",
    )
    .bind(secret_hash)
    .bind(now_ms)
    .bind(hash)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else { return Ok(false) };
    let account: String = row.try_get("id")?;
    // The other codes that were asked for: whoever reads the mailbox later must not find a good one.
    sqlx_core::query::query(
        "UPDATE account.password_reset SET consumed_at = to_timestamp($2::bigint / 1000.0) \
         WHERE account_id = $1::text::uuid AND consumed_at IS NULL",
    )
    .bind(&account)
    .bind(now_ms)
    .execute(&mut *tx)
    .await?;
    session::revoke_all(&mut tx, &account, now_ms).await?;
    mail::enqueue(&mut tx, &account, Template::PasswordChanged, None, now_ms).await?;
    tx.commit().await?;
    tracing::info!(event = "password_changed", account = %account, "password reset");
    Ok(true)
}

#[derive(Serialize)]
struct DeletedResponse {
    /// Until when the operators of the services can bring the account back, in Unix seconds.
    recoverable_until: u64,
}

/// Closes the account at once. The retention pass deletes it when the time to have it back is over.
async fn delete_account(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(claims) = session::bearer(&state, &headers) else {
        return json_error(StatusCode::UNAUTHORIZED, "invalid_token");
    };
    match close_account(&state, &format!("{:032x}", claims.account)).await {
        Ok(Some(recoverable_until)) => Json(DeletedResponse { recoverable_until }).into_response(),
        // It is deleted for good, and the token has not expired yet.
        Ok(None) => json_error(StatusCode::UNAUTHORIZED, "invalid_token"),
        Err(error) => failed(&error, "deletion failed"),
    }
}

async fn close_account(state: &AppState, account: &str) -> Result<Option<u64>> {
    let now_ms = state.clock.unix_ms();
    let mut tx = state.pool.begin().await?;
    let row = sqlx_core::query::query(
        "UPDATE account.account \
         SET disabled_at = coalesce(disabled_at, to_timestamp($2::bigint / 1000.0)) \
         WHERE id = $1::text::uuid \
         RETURNING (extract(epoch FROM disabled_at) * 1000)::bigint AS disabled_ms",
    )
    .bind(account)
    .bind(now_ms)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else { return Ok(None) };
    session::revoke_all(&mut tx, account, now_ms).await?;
    tx.commit().await?;
    tracing::info!(event = "account_deleted", account = %account, "deleted by its owner");
    let disabled_ms: i64 = row.try_get("disabled_ms")?;
    Ok(Some(unix_secs(disabled_ms.saturating_add(ACCOUNT_MS))))
}

pub(crate) fn email_is_valid(email: &str) -> bool {
    if email.is_empty() || email.len() > MAX_EMAIL_BYTES {
        return false;
    }
    if email
        .bytes()
        .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
    {
        return false;
    }
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    if local.is_empty()
        || local.len() > 64
        || domain.is_empty()
        || domain.contains('@')
        || local.starts_with('.')
        || local.ends_with('.')
        || local.contains("..")
    {
        return false;
    }
    if !local
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+/=?^_`{|}~.-".contains(&byte))
    {
        return false;
    }
    if domain.starts_with('.') || domain.ends_with('.') || domain.contains("..") {
        return false;
    }
    let mut labels = domain.split('.');
    if labels.clone().count() < 2 {
        return false;
    }
    labels.all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    })
}

fn password_is_valid(password: &str) -> bool {
    (MIN_PASSWORD_BYTES..=MAX_PASSWORD_BYTES).contains(&password.len())
        && password.chars().any(|ch| !ch.is_whitespace())
}

fn display_name_is_valid(display_name: &str) -> bool {
    !display_name.trim().is_empty()
        && display_name.chars().count() <= MAX_DISPLAY_NAME_CHARS
        && !display_name.chars().any(char::is_control)
}

pub(crate) fn invalid_fields(fields: Vec<&'static str>) -> Response {
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(InvalidFieldsResponse {
            error: "invalid_fields",
            fields,
        }),
    )
        .into_response()
}

pub(crate) fn busy() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(header::RETRY_AFTER, "1")],
        Json(ErrorResponse { error: "busy" }),
    )
        .into_response()
}

pub(crate) fn internal_error() -> Response {
    json_error(StatusCode::INTERNAL_SERVER_ERROR, "internal_error")
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use argon2::password_hash::PasswordHash;
    use axum::body::{Body, to_bytes};
    use axum::http::{Method, Request, StatusCode, header};
    use sixm_telemetry::clock::VirtualClock;
    use sqlx_postgres::PgPoolOptions;
    use tower::ServiceExt;

    use super::{
        LOCKOUT_BASE_MS, LOCKOUT_CAP_MS, LockoutState, MAX_FAILED_ATTEMPTS, PasswordCheck,
        PasswordParams, clear_failed_attempts, hash_password, lockout_active, next_failed_attempt,
        record_failed_attempt, verify_password,
    };
    use crate::app::{AppState, build_router};
    use crate::config::Config;
    use crate::signing::SigningKeys;
    use sqlx_core::row::Row;

    fn cheap_params() -> PasswordParams {
        PasswordParams {
            memory_kib: 1024,
            iterations: 1,
            parallelism: 1,
        }
    }

    #[test]
    fn phc_round_trip() {
        let params = cheap_params();
        let password = "correct horse battery staple";
        let phc = hash_password(password, &params).unwrap();
        assert!(phc.starts_with("$argon2id$v=19$"), "{phc}");
        let parsed = PasswordHash::new(&phc).unwrap();
        assert_eq!(parsed.params.get_decimal("m"), Some(params.memory_kib));
        assert_eq!(parsed.params.get_decimal("t"), Some(params.iterations));
        assert_eq!(parsed.params.get_decimal("p"), Some(params.parallelism));
        assert_eq!(
            verify_password(password, &phc, &params).unwrap(),
            PasswordCheck::Verified
        );
        assert!(matches!(
            verify_password("wrong password", &phc, &params),
            Err(crate::Error::PasswordMismatch)
        ));
        let other = hash_password(password, &params).unwrap();
        assert_ne!(phc, other, "each hash uses a fresh salt");
    }

    #[test]
    fn rehash_when_parameters_change() {
        let old = PasswordParams {
            memory_kib: 1024,
            iterations: 1,
            parallelism: 1,
        };
        let raised = PasswordParams {
            memory_kib: 2048,
            iterations: 2,
            parallelism: 1,
        };
        let password = "correct horse battery staple";
        let stored = hash_password(password, &old).unwrap();
        let PasswordCheck::Rehash(rehashed) = verify_password(password, &stored, &raised).unwrap()
        else {
            panic!("raising m and t must request a rehash");
        };
        let parsed = PasswordHash::new(&rehashed).unwrap();
        assert_eq!(parsed.params.get_decimal("m"), Some(raised.memory_kib));
        assert_eq!(parsed.params.get_decimal("t"), Some(raised.iterations));
        assert_eq!(parsed.params.get_decimal("p"), Some(raised.parallelism));
        assert_eq!(
            verify_password(password, &rehashed, &raised).unwrap(),
            PasswordCheck::Verified
        );
        assert!(matches!(
            verify_password("wrong password", &rehashed, &raised),
            Err(crate::Error::PasswordMismatch)
        ));
        assert_eq!(
            verify_password(password, &stored, &old).unwrap(),
            PasswordCheck::Verified
        );
    }

    #[test]
    fn unsupported_algorithm_or_invalid_params_are_hash_errors() {
        let params = cheap_params();
        let password = "correct horse battery staple";
        let phc = hash_password(password, &params).unwrap();

        let unknown_algorithm = phc.replacen("$argon2id$", "$argon2x$", 1);
        assert!(matches!(
            verify_password(password, &unknown_algorithm, &params),
            Err(crate::Error::PasswordHash(_))
        ));

        let invalid_params = phc.replacen("m=1024", "m=1", 1);
        assert_ne!(invalid_params, phc);
        assert!(matches!(
            verify_password(password, &invalid_params, &params),
            Err(crate::Error::PasswordHash(_))
        ));
    }

    #[test]
    fn parameters_are_the_configured_ones() {
        let config = Config {
            argon2_memory_kib: 2048,
            argon2_iterations: 2,
            argon2_parallelism: 1,
            ..Config::default()
        };
        let params = PasswordParams::from_config(&config);
        let phc = hash_password("correct horse battery staple", &params).unwrap();
        let parsed = PasswordHash::new(&phc).unwrap();
        assert_eq!(parsed.algorithm.as_str(), "argon2id");
        assert_eq!(
            parsed.params.get_decimal("m").map(u64::from),
            Some(u64::from(config.argon2_memory_kib))
        );
        assert_eq!(
            parsed.params.get_decimal("t").map(u64::from),
            Some(u64::from(config.argon2_iterations))
        );
        assert_eq!(
            parsed.params.get_decimal("p").map(u64::from),
            Some(u64::from(config.argon2_parallelism))
        );
    }

    #[test]
    fn lockout_doubles_from_ten_failures_to_cap() {
        let now = 1_700_000_000_000;
        assert_eq!(
            next_failed_attempt(8, now),
            LockoutState {
                failed_attempts: 9,
                locked_until_unix_ms: None,
            }
        );
        let ten = next_failed_attempt(9, now);
        assert_eq!(ten.failed_attempts, MAX_FAILED_ATTEMPTS);
        assert_eq!(ten.locked_until_unix_ms, Some(now + LOCKOUT_BASE_MS));
        assert!(lockout_active(ten.locked_until_unix_ms, now));
        assert!(!lockout_active(
            ten.locked_until_unix_ms,
            now + LOCKOUT_BASE_MS
        ));

        let eleven = next_failed_attempt(10, now);
        assert_eq!(eleven.locked_until_unix_ms, Some(now + LOCKOUT_BASE_MS * 2));

        let mut state = eleven;
        for _ in 0..20 {
            state = next_failed_attempt(state.failed_attempts, now);
        }
        assert_eq!(state.locked_until_unix_ms, Some(now + LOCKOUT_CAP_MS));
    }

    fn dead_pool() -> sqlx_postgres::PgPool {
        PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_millis(50))
            .connect_lazy("postgres://sixm:sixm@127.0.0.1:1/sixm_services")
            .unwrap()
    }

    fn test_state(pool: sqlx_postgres::PgPool) -> AppState {
        AppState::new(
            pool,
            SigningKeys::empty(),
            Arc::new(VirtualClock::new(0, 0)),
        )
    }

    async fn post_account(app: axum::Router, body: serde_json::Value) -> axum::response::Response {
        app.oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/accounts")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
    }

    async fn post_raw_body(app: axum::Router, body: &str) -> axum::response::Response {
        app.oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/accounts")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_owned()))
                .unwrap(),
        )
        .await
        .unwrap()
    }

    fn assert_no_store(response: &axum::response::Response) {
        assert_eq!(
            response
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok()),
            Some("no-store")
        );
    }

    #[tokio::test]
    async fn semaphore_saturation_is_503() {
        let state = test_state(dead_pool());
        let _taken = state.hash_slots.take_all();
        let app = build_router(state);
        let response = post_account(
            app,
            serde_json::json!({
                "email": "player@example.test",
                "password": "correct horse",
                "display_name": "Player"
            }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_no_store(&response);
        assert_eq!(
            response
                .headers()
                .get(header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok()),
            Some("1")
        );
        let bytes = to_bytes(response.into_body(), 1024).await.unwrap();
        let body = String::from_utf8_lossy(&bytes);
        assert!(!body.contains("correct horse"), "{body}");
        assert!(!body.contains("player@example.test"), "{body}");
    }

    #[tokio::test]
    async fn lockout_helpers_update_account_row() {
        let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
            eprintln!(
                "SIXM_TEST_DATABASE_URL is not set; skipping lockout_helpers_update_account_row"
            );
            return;
        };
        let config = Config {
            database_url,
            pool_size: 2,
            ..Config::default()
        };
        let state = crate::app::AppState::connect(&config)
            .await
            .expect("connect test database");
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let email = format!("lockout-{}-{nanos}@example.test", std::process::id());
        let row = sqlx_core::query::query(
            "INSERT INTO account.account (email, password_hash, display_name) \
             VALUES ($1, '$argon2id$placeholder', 'Lockout Test') RETURNING id::text",
        )
        .bind(&email)
        .fetch_one(&state.pool)
        .await
        .unwrap();
        let account_id: String = row.try_get("id").unwrap();
        let now = 1_700_000_000_000;
        for attempt in 1..=MAX_FAILED_ATTEMPTS {
            let next = record_failed_attempt(&state.pool, &account_id, now)
                .await
                .unwrap();
            assert_eq!(next.failed_attempts, attempt);
        }
        let row = sqlx_core::query::query(
            "SELECT failed_attempts, (locked_until IS NOT NULL) AS locked \
             FROM account.account WHERE id = ($1::text)::uuid",
        )
        .bind(&account_id)
        .fetch_one(&state.pool)
        .await
        .unwrap();
        let failed: i16 = row.try_get("failed_attempts").unwrap();
        let locked: bool = row.try_get("locked").unwrap();
        assert_eq!(failed, MAX_FAILED_ATTEMPTS);
        assert!(locked);
        clear_failed_attempts(&state.pool, &account_id)
            .await
            .unwrap();
        let row = sqlx_core::query::query(
            "SELECT failed_attempts, (locked_until IS NOT NULL) AS locked \
             FROM account.account WHERE id = ($1::text)::uuid",
        )
        .bind(&account_id)
        .fetch_one(&state.pool)
        .await
        .unwrap();
        let failed: i16 = row.try_get("failed_attempts").unwrap();
        let locked: bool = row.try_get("locked").unwrap();
        assert_eq!(failed, 0);
        assert!(!locked);
    }

    #[tokio::test]
    async fn malformed_registration_is_422_with_field_list() {
        let app = build_router(test_state(dead_pool()));
        let response = post_account(
            app,
            serde_json::json!({
                "email": "not-an-email",
                "password": "short",
                "display_name": "Player"
            }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_no_store(&response);
        let bytes = to_bytes(response.into_body(), 1024).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let fields = body["fields"].as_array().expect("field list");
        assert!(fields.iter().any(|field| field == "email"), "{body}");
        assert!(fields.iter().any(|field| field == "password"), "{body}");
        assert!(!String::from_utf8_lossy(&bytes).contains("short"));
    }

    #[tokio::test]
    async fn malformed_json_is_static_400_with_no_store() {
        let app = build_router(test_state(dead_pool()));
        let body = r#"{"email":"player@example.test","password":"correct horse"#;
        let response = post_raw_body(app, body).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_no_store(&response);
        let bytes = to_bytes(response.into_body(), 1024).await.unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert_eq!(text, r#"{"error":"invalid_request"}"#);
        assert!(!text.contains("correct horse"), "{text}");
        assert!(!text.contains("player@example.test"), "{text}");
    }

    #[tokio::test]
    async fn schema_mismatch_json_is_static_422_with_no_store() {
        let app = build_router(test_state(dead_pool()));
        let body = r#"{"email":"player@example.test","password":"correct horse"}"#;
        let response = post_raw_body(app, body).await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_no_store(&response);
        let bytes = to_bytes(response.into_body(), 1024).await.unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert_eq!(text, r#"{"error":"invalid_request"}"#);
        assert!(!text.contains("correct horse"), "{text}");
    }

    #[tokio::test]
    async fn oversized_body_is_413_with_static_json_and_no_store() {
        let app = build_router(test_state(dead_pool()));
        let password = "correct horse battery staple";
        let body = serde_json::json!({
            "email": "player@example.test",
            "password": password,
            "display_name": "x".repeat(2048),
        })
        .to_string();
        assert!(body.len() > 1024);
        let response = post_raw_body(app, &body).await;
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_no_store(&response);
        let bytes = to_bytes(response.into_body(), 1024).await.unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert_eq!(text, r#"{"error":"payload_too_large"}"#);
        assert!(!text.contains(password), "{text}");
    }
}
