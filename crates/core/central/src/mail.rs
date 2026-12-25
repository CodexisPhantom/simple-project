//! Mail to the owners of accounts.
//!
//! A request only writes a row, in the transaction of what it does, so mail is neither lost when the
//! provider is down nor sent for something that did not happen. A task sends the rows, up to five
//! times each. A row holds a live secret until then, and nothing of it afterwards (services.md §9).

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use sqlx_core::query::query;
use sqlx_core::row::Row;
use sqlx_core::transaction::Transaction;
use sqlx_postgres::Postgres;
use tokio::time::MissedTickBehavior;
use ureq::tls::{RootCerts, TlsConfig};
use zeroize::Zeroizing;

use crate::account::{RESET_TTL_MS, VERIFICATION_TTL_MS};
use crate::app::AppState;
use crate::{Error, Result};

/// Time between two looks for mail that is due.
const POLL_INTERVAL: Duration = Duration::from_secs(5);
/// How long to wait after each attempt that failed. After the one that follows the last, the mail is
/// given up.
const BACKOFF_MS: [i64; 4] = [60_000, 5 * 60_000, 30 * 60_000, 2 * 60 * 60_000];
/// The longest a provider may ask to wait.
const MAX_WAIT_MS: i64 = 24 * 60 * 60 * 1000;
/// Longest refusal of a provider that is logged, in characters.
const MAX_REASON_CHARS: usize = 200;

/// One mail as the provider gets it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mail {
    /// The same for every attempt, so that a provider can drop the second of two.
    pub id: String,
    /// The address of the account.
    pub to: String,
    /// One line.
    pub subject: String,
    /// Plain text.
    pub text: String,
}

/// Why a provider did not take a mail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MailError {
    /// It may take it later; not before this time, if it said so.
    Later(Option<Duration>, String),
    /// It will never take it.
    Never(String),
}

/// Whoever delivers the mail. A fork that has another provider writes another one of these.
pub trait Mailer: Send + Sync {
    /// Hands over one mail. It may block: it runs on a thread for that.
    fn send(&self, mail: &Mail) -> std::result::Result<(), MailError>;
}

/// The provider over HTTPS: `POST` of a JSON object with `from`, `to`, `subject` and `text`, a bearer
/// key, and the id of the mail as `Idempotency-Key`. That is how Resend takes mail, for one.
pub(crate) struct HttpMailer {
    agent: ureq::Agent,
    endpoint: String,
    from: String,
    api_key: Zeroizing<String>,
}

impl HttpMailer {
    pub(crate) fn new(
        endpoint: String,
        from: String,
        api_key: Zeroizing<String>,
        timeout: Duration,
    ) -> Self {
        let tls = TlsConfig::builder()
            .root_certs(RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(ring())
            .build();
        let config = ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(timeout))
            // The key goes to the endpoint and nowhere else.
            .max_redirects(0)
            .http_status_as_error(false)
            .build();
        Self {
            agent: config.new_agent(),
            endpoint,
            from,
            api_key,
        }
    }
}

/// The provider that the workspace uses, also for the TLS of the listener (`tls`). It is deprecated for
/// its lack of post-quantum key exchange, as in `sixm-net`.
#[allow(deprecated)]
pub(crate) fn ring() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

impl Mailer for HttpMailer {
    fn send(&self, mail: &Mail) -> std::result::Result<(), MailError> {
        let body = json!({
            "from": self.from,
            "to": [mail.to],
            "subject": mail.subject,
            "text": mail.text,
        });
        let answer = self
            .agent
            .post(&self.endpoint)
            .header("authorization", format!("Bearer {}", self.api_key.as_str()))
            .header("content-type", "application/json")
            .header("idempotency-key", &mail.id)
            .send(body.to_string())
            .map_err(|error| MailError::Later(None, error.to_string()))?;
        let status = answer.status().as_u16();
        let reason = format!("the provider answered {status}");
        match status {
            200..300 => Ok(()),
            // The mail itself is wrong. A wrong key or a full quota is not the fault of the mail.
            400 | 422 => Err(MailError::Never(reason)),
            _ => {
                let wait = answer.headers().get("retry-after");
                let wait = wait.and_then(|secs| secs.to_str().ok()?.parse().ok());
                Err(MailError::Later(wait.map(Duration::from_secs), reason))
            }
        }
    }
}

/// What a mail is about. The name is in the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Template {
    VerifyEmail,
    AlreadyRegistered,
    PasswordReset,
    PasswordChanged,
    SessionReused,
}

impl Template {
    const ALL: [Self; 5] = [
        Self::VerifyEmail,
        Self::AlreadyRegistered,
        Self::PasswordReset,
        Self::PasswordChanged,
        Self::SessionReused,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::VerifyEmail => "verify_email",
            Self::AlreadyRegistered => "already_registered",
            Self::PasswordReset => "password_reset",
            Self::PasswordChanged => "password_changed",
            Self::SessionReused => "session_reused",
        }
    }

    /// How long the mail is of use.
    fn ttl_ms(self) -> i64 {
        match self {
            Self::PasswordReset => RESET_TTL_MS,
            _ => VERIFICATION_TTL_MS,
        }
    }

    /// The subject and the text. `secret` is the one thing in a payload.
    fn render(self, secret: &str) -> (&'static str, String) {
        match self {
            Self::VerifyEmail => (
                "Confirm your email address for SixM",
                format!(
                    "Somebody made a SixM account with this email address.\n\n\
                     If that was you, copy this code into the launcher. It is good for 24 hours:\n\n\
                     {secret}\n\n\
                     If it was not you, ignore this mail: without the code, nobody can use the \
                     account.\n"
                ),
            ),
            Self::AlreadyRegistered => (
                "You already have a SixM account",
                "Somebody tried to make a SixM account with this email address, but it has one \
                 already.\n\n\
                 If that was you, log in with the password you have, or reset it in the launcher.\n\
                 If it was not you, there is nothing to do.\n"
                    .to_owned(),
            ),
            Self::PasswordReset => (
                "Reset your SixM password",
                format!(
                    "Somebody asked to reset the password of your SixM account.\n\n\
                     If that was you, copy this code into the launcher. It is good for 30 minutes \
                     and works once:\n\n\
                     {secret}\n\n\
                     If it was not you, ignore this mail: your password stays as it is.\n"
                ),
            ),
            Self::PasswordChanged => (
                "Your SixM password was changed",
                "The password of your SixM account was changed, and every device was logged \
                 out.\n\n\
                 If that was not you, somebody can read your mail. Change the password of your \
                 mailbox first, then reset the one of SixM in the launcher.\n"
                    .to_owned(),
            ),
            Self::SessionReused => (
                "A SixM login was ended",
                "A login of your SixM account was used from two places, which happens when \
                 somebody copies it. It was ended, and you have to log in again.\n\n\
                 If you do not know why, change your password in the launcher.\n"
                    .to_owned(),
            ),
        }
    }
}

/// Writes the row of a mail to the owner of `account`.
pub(crate) async fn enqueue(
    tx: &mut Transaction<'_, Postgres>,
    account: &str,
    template: Template,
    secret: Option<&str>,
    now_ms: i64,
) -> Result<()> {
    let payload = secret.map_or_else(|| json!({}), |secret| json!({ "secret": secret }));
    query(
        "INSERT INTO account.mail_job (to_address, template, payload, created_at, next_attempt_at) \
         SELECT email, $2, $3, to_timestamp($4::bigint / 1000.0), to_timestamp($4::bigint / 1000.0) \
         FROM account.account WHERE id = $1::text::uuid",
    )
    .bind(account)
    .bind(template.name())
    .bind(payload)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Sends the mail that is due the longest, or returns `false` when none is.
///
/// The row is locked meanwhile, so a second worker takes another one. If the process ends between the
/// provider and the commit, the mail goes out again with the same id.
pub(crate) async fn send_next(state: &AppState, mailer: &Arc<dyn Mailer>) -> Result<bool> {
    let now_ms = state.clock.unix_ms();
    let mut tx = state.pool.begin().await?;
    let row = query(
        "SELECT id::text, to_address::text, template, payload, attempts, \
             (extract(epoch FROM created_at) * 1000)::bigint AS created_ms \
         FROM account.mail_job WHERE next_attempt_at <= to_timestamp($1::bigint / 1000.0) \
         ORDER BY next_attempt_at LIMIT 1 FOR UPDATE SKIP LOCKED",
    )
    .bind(now_ms)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else { return Ok(false) };
    let id: String = row.try_get("id")?;
    let name: String = row.try_get("template")?;
    let attempts: i16 = row.try_get("attempts")?;
    let created_ms: i64 = row.try_get("created_ms")?;
    let payload: Value = row.try_get("payload")?;

    let template = Template::ALL
        .into_iter()
        .find(|template| template.name() == name);
    let sent = match template {
        None => Err(MailError::Never("no such template".to_owned())),
        Some(template) if created_ms.saturating_add(template.ttl_ms()) <= now_ms => {
            Err(MailError::Never("it came too late".to_owned()))
        }
        Some(template) => {
            let (subject, text) = template.render(payload["secret"].as_str().unwrap_or_default());
            let mail = Mail {
                id: id.clone(),
                to: row.try_get("to_address")?,
                subject: subject.to_owned(),
                text,
            };
            let mailer = Arc::clone(mailer);
            tokio::task::spawn_blocking(move || mailer.send(&mail))
                .await
                .unwrap_or_else(|error| Err(MailError::Later(None, error.to_string())))
        }
    };

    let attempts = attempts.saturating_add(1);
    let backoff = usize::try_from(attempts - 1)
        .ok()
        .and_then(|at| BACKOFF_MS.get(at));
    let next_ms = match (&sent, backoff) {
        (Err(MailError::Later(wait, _)), Some(&backoff)) => {
            let wait = wait.map_or(0, |wait| {
                i64::try_from(wait.as_millis()).unwrap_or(i64::MAX)
            });
            Some(now_ms.saturating_add(backoff.max(wait.min(MAX_WAIT_MS))))
        }
        _ => None,
    };
    query(
        "UPDATE account.mail_job SET attempts = $2, \
             sent_at = CASE WHEN $3 THEN to_timestamp($4::bigint / 1000.0) END, \
             next_attempt_at = to_timestamp($5::bigint / 1000.0), \
             payload = CASE WHEN $5::bigint IS NULL THEN '{}' ELSE payload END \
         WHERE id = $1::text::uuid",
    )
    .bind(&id)
    .bind(attempts)
    .bind(sent.is_ok())
    .bind(now_ms)
    .bind(next_ms)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    match sent {
        Ok(()) => {
            tracing::info!(event = "mail_sent", mail = %id, template = %name, attempts, "sent")
        }
        Err(MailError::Later(_, reason) | MailError::Never(reason)) => {
            let reason: String = reason.chars().take(MAX_REASON_CHARS).collect();
            if next_ms.is_some() {
                tracing::warn!(event = "mail_delayed", mail = %id, template = %name, attempts, reason, "not sent yet");
            } else {
                tracing::error!(event = "mail_given_up", mail = %id, template = %name, attempts, reason, "not sent");
            }
        }
    }
    Ok(true)
}

/// Sends what is due until the task is dropped with the runtime.
pub(crate) async fn send_forever(state: AppState, mailer: Arc<dyn Mailer>) {
    let mut ticks = tokio::time::interval(POLL_INTERVAL);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut is_failing = false;
    loop {
        ticks.tick().await;
        loop {
            match send_next(&state, &mailer).await {
                Ok(true) => is_failing = false,
                Ok(false) => {
                    is_failing = false;
                    break;
                }
                Err(error) => {
                    // Once for each outage of the database.
                    if !is_failing {
                        tracing::error!(event = "mail_error", error = %error, "cannot read the outbox");
                    }
                    is_failing = true;
                    break;
                }
            }
        }
    }
}

/// The provider of the config, if it names one.
pub(crate) fn from_config(config: &crate::Config) -> Result<Option<Arc<dyn Mailer>>> {
    let (Some(endpoint), Some(from)) = (&config.mail_provider_endpoint, &config.mail_from) else {
        return Ok(None);
    };
    let api_key = config.mail_api_key()?.ok_or_else(|| Error::InvalidConfig {
        field: "mail_api_key_env",
        reason: format!("{} is not set", config.mail_api_key_env),
    })?;
    Ok(Some(Arc::new(HttpMailer::new(
        endpoint.clone(),
        from.clone(),
        api_key,
        Duration::from_millis(config.request_timeout_ms),
    ))))
}

#[cfg(test)]
pub(crate) mod tests;
