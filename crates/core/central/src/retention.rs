//! Forgets what the services promised to forget (services.md §10).
//!
//! Each rule is one statement that finds what is too old, so a pass that did not run is made up for
//! by the next one, and two instances may run it at the same time.

use std::time::Duration;

use sqlx_core::query::query;
use tokio::time::MissedTickBehavior;

use crate::app::AppState;
use crate::{Result, report};

const PASS_INTERVAL: Duration = Duration::from_secs(60 * 60);
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Time in which the owner of a deleted account can have it back.
pub(crate) const ACCOUNT_MS: i64 = 30 * DAY_MS;
/// A mail that is sent or given up: its row has the address.
const MAIL_MS: i64 = 30 * DAY_MS;
/// The code of a mail after its use.
const USED_SECRET_MS: i64 = 60 * 60 * 1000;
/// The last network a server was seen from, after it left the list.
const OBSERVED_IP_MS: i64 = 7 * DAY_MS;
/// A diagnostics report.
const REPORT_MS: i64 = 30 * DAY_MS;
/// What a player said of a server, and who it was.
const SERVER_REPORT_MS: i64 = 90 * DAY_MS;
/// A server that left the list, unless an administrator took it off: that has to last.
const SERVER_MS: i64 = 90 * DAY_MS;

/// Changes what is older than `age_ms`, and returns how many rows that were.
async fn forget(state: &AppState, sql: &str, age_ms: i64) -> Result<u64> {
    let before_ms = state.clock.unix_ms().saturating_sub(age_ms);
    let done = query(sql).bind(before_ms).execute(&state.pool).await?;
    Ok(done.rows_affected())
}

/// Applies every rule once.
pub(crate) async fn pass(state: &AppState) -> Result<()> {
    // An account that is deleted has no younger ones, and they have to go before it.
    let before_ms = state.clock.unix_ms().saturating_sub(REPORT_MS);
    let reports = report::forget(state, before_ms).await?;
    // Mail has the address and not the account, so it goes first.
    let account_mails = forget(
        state,
        "DELETE FROM account.mail_job m USING account.account a \
         WHERE a.email = m.to_address AND a.disabled_at <= to_timestamp($1::bigint / 1000.0)",
        ACCOUNT_MS,
    )
    .await?;
    // Its sessions and secrets go with it.
    let accounts = forget(
        state,
        "DELETE FROM account.account WHERE disabled_at <= to_timestamp($1::bigint / 1000.0)",
        ACCOUNT_MS,
    )
    .await?;
    let old_mails = forget(
        state,
        "DELETE FROM account.mail_job \
         WHERE next_attempt_at IS NULL AND created_at <= to_timestamp($1::bigint / 1000.0)",
        MAIL_MS,
    )
    .await?;
    let mut secrets = 0;
    for sql in [
        "DELETE FROM account.email_verification WHERE expires_at <= to_timestamp($1::bigint / 1000.0)",
        "DELETE FROM account.password_reset WHERE expires_at <= to_timestamp($1::bigint / 1000.0)",
    ] {
        secrets += forget(state, sql, 0).await?;
    }
    for sql in [
        "DELETE FROM account.email_verification WHERE consumed_at <= to_timestamp($1::bigint / 1000.0)",
        "DELETE FROM account.password_reset WHERE consumed_at <= to_timestamp($1::bigint / 1000.0)",
    ] {
        secrets += forget(state, sql, USED_SECRET_MS).await?;
    }
    // Thirty days after it was made, and with it the hash and the network. A token that was used up
    // stays until then: it tells that somebody copied it.
    let sessions = forget(
        state,
        "DELETE FROM session.session WHERE expires_at <= to_timestamp($1::bigint / 1000.0)",
        0,
    )
    .await?;
    let observed_ips = forget(
        state,
        "UPDATE listing.server SET observed_ip = NULL WHERE NOT listed AND observed_ip IS NOT NULL \
             AND last_heartbeat_at <= to_timestamp($1::bigint / 1000.0)",
        OBSERVED_IP_MS,
    )
    .await?;
    let server_reports = forget(
        state,
        "DELETE FROM listing.server_report WHERE created_at <= to_timestamp($1::bigint / 1000.0)",
        SERVER_REPORT_MS,
    )
    .await?;
    let servers = forget(
        state,
        "DELETE FROM listing.server s WHERE NOT listed AND moderation = 0 \
             AND last_heartbeat_at <= to_timestamp($1::bigint / 1000.0) \
             AND NOT EXISTS (SELECT FROM listing.server_report r WHERE r.server_id = s.id)",
        SERVER_MS,
    )
    .await?;
    tracing::info!(
        event = "retention_pass",
        accounts,
        mails = account_mails + old_mails,
        secrets,
        sessions,
        observed_ips,
        servers,
        reports,
        server_reports,
        "old data is gone"
    );
    Ok(())
}

/// Runs a pass at once and then every hour, until the task is dropped with the runtime.
pub(crate) async fn run_forever(state: AppState) {
    let mut ticks = tokio::time::interval(PASS_INTERVAL);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        if let Err(error) = pass(&state).await {
            state.metrics.pass_errors.add(1);
            tracing::error!(event = "retention_error", error = %error, "old data is still there");
        }
    }
}

#[cfg(test)]
mod tests;
