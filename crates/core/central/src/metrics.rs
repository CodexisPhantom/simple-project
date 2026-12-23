//! What these services measure of themselves (services.md §13).
//!
//! [`router`] shows it in the text format of Prometheus, on an address of its own. `ops/alerts.yml` has
//! the limits, and `docs/plan/services-runbook.md` what to do when one is passed.

use std::time::Duration;

use axum::Router;
use axum::extract::{MatchedPath, Request, State};
use axum::http::{Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use sixm_telemetry::MonotonicUs;
use sixm_telemetry::metrics::{
    Counter, Gauge, Histogram, MetricsReader, PER_REQUEST_BOUNDS_US, Registry, export, names,
};
use sqlx_core::query::query;
use sqlx_core::row::Row;

use crate::Result;
use crate::app::AppState;

/// How long a look into the database may take. Whoever asks gives up after 10 s.
const PATIENCE: Duration = Duration::from_secs(5);

/// The metrics of one instance of the services.
#[derive(Clone)]
pub(crate) struct Metrics {
    reader: MetricsReader,
    heartbeat_us: Histogram,
    heartbeat_errors: Counter,
    browse_us: Histogram,
    errors: Counter,
    /// Password hashes that are being worked on.
    pub(crate) password_hashes: Gauge,
    /// Requests refused because of them.
    pub(crate) password_busy: Counter,
    mail_queued: Gauge,
    mail_oldest_s: Gauge,
    db_up: Gauge,
    db_connections_used: Gauge,
    /// Passes over silent servers or old data that failed.
    pub(crate) pass_errors: Counter,
    /// Servers the sweeper took off the list.
    pub(crate) listings_expired: Counter,
    /// Heartbeats with a rise in players that is hard to believe.
    pub(crate) implausible_counts: Counter,
    servers_flagged: Gauge,
    /// Sessions that ended because a used refresh token came back.
    pub(crate) sessions_reused: Counter,
    /// In the order of [`names::SERVICES_TICKETS_REFUSED_TOTAL`].
    tickets_refused: [Counter; 3],
    reports_taken: Counter,
    reports_refused: Counter,
}

impl Metrics {
    pub(crate) fn new() -> Self {
        let registry = Registry::new();
        let known = "a name of its own, and bounds that rise";
        let counter = |name| registry.counter(name).expect(known);
        let gauge = |name| registry.gauge(name).expect(known);
        let histogram = |name| {
            let made = registry.histogram(name, PER_REQUEST_BOUNDS_US);
            made.expect(known)
        };
        Self {
            reader: registry.reader(),
            heartbeat_us: histogram(names::SERVICES_HEARTBEAT_US),
            heartbeat_errors: counter(names::SERVICES_HEARTBEAT_ERRORS_TOTAL),
            browse_us: histogram(names::SERVICES_BROWSE_US),
            errors: counter(names::SERVICES_ERRORS_TOTAL),
            password_hashes: gauge(names::SERVICES_PASSWORD_HASHES),
            password_busy: counter(names::SERVICES_PASSWORD_BUSY_TOTAL),
            mail_queued: gauge(names::SERVICES_MAIL_QUEUED),
            mail_oldest_s: gauge(names::SERVICES_MAIL_OLDEST_S),
            db_up: gauge(names::SERVICES_DB_UP),
            db_connections_used: gauge(names::SERVICES_DB_CONNECTIONS_USED),
            pass_errors: counter(names::SERVICES_PASS_ERRORS_TOTAL),
            listings_expired: counter(names::SERVICES_LISTINGS_EXPIRED_TOTAL),
            implausible_counts: counter(names::SERVICES_IMPLAUSIBLE_COUNTS_TOTAL),
            servers_flagged: gauge(names::SERVICES_SERVERS_FLAGGED),
            sessions_reused: counter(names::SERVICES_SESSIONS_REUSED_TOTAL),
            tickets_refused: names::SERVICES_TICKETS_REFUSED_TOTAL.map(counter),
            reports_taken: counter(names::SERVICES_REPORTS_TAKEN_TOTAL),
            reports_refused: counter(names::SERVICES_REPORTS_REFUSED_TOTAL),
        }
    }

    /// `code` is the one in the answer.
    pub(crate) fn ticket_refused(&self, code: &str) {
        let label = format!("{{reason=\"{code}\"}}");
        let names = names::SERVICES_TICKETS_REFUSED_TOTAL.iter();
        let found = names
            .zip(&self.tickets_refused)
            .find(|(name, _)| name.ends_with(&label));
        debug_assert!(found.is_some(), "no metric for {code}");
        if let Some((_, counter)) = found {
            counter.add(1);
        }
    }

    fn text(&self) -> String {
        let mut samples = Vec::new();
        self.reader.snapshot(&mut samples);
        export::prometheus(&samples)
    }
}

/// Measures every request, in front of everything else.
pub(crate) async fn observe(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let route = request.extensions().get::<MatchedPath>().cloned();
    let method = request.method().clone();
    let started = state.clock.monotonic_us();
    let response = next.run(request).await;
    let metrics = &state.metrics;
    let is_error = response.status().is_server_error();
    match (&method, route.as_ref().map_or("", MatchedPath::as_str)) {
        // It says 503 while the database is away, which has a metric of its own.
        (_, "/v1/healthz") => return response,
        (&Method::POST, "/v1/servers/{id}/heartbeat") => {
            metrics.heartbeat_us.record(since(&state, started));
            metrics.heartbeat_errors.add(is_error.into());
        }
        (&Method::GET, "/v1/servers") => metrics.browse_us.record(since(&state, started)),
        (&Method::POST, "/v1/reports/diagnostics") => match response.status() {
            StatusCode::CREATED => metrics.reports_taken.add(1),
            _ => metrics.reports_refused.add(1),
        },
        _ => {}
    }
    metrics.errors.add(is_error.into());
    response
}

fn since(state: &AppState, started: MonotonicUs) -> u64 {
    let passed = state.clock.monotonic_us().0 - started.0;
    u64::try_from(passed).unwrap_or(0)
}

/// `GET /metrics` for whoever watches these services. It has no secret and nobody's data in it, but
/// it is nobody's business either: serve it where only the watcher gets.
pub fn router(state: AppState) -> Router {
    Router::new().route("/metrics", get(show)).with_state(state)
}

async fn show(State(state): State<AppState>) -> impl IntoResponse {
    let metrics = &state.metrics;
    let looked = tokio::time::timeout(PATIENCE, look(&state)).await;
    // What is in the database keeps its last value while nobody can look.
    metrics.db_up.set(matches!(looked, Ok(Ok(()))).into());
    let used = state.pool.size() as usize;
    let used = used.saturating_sub(state.pool.num_idle());
    let used = i64::try_from(used).unwrap_or(i64::MAX);
    metrics.db_connections_used.set(used);
    let kind = "text/plain; version=0.0.4";
    ([(header::CONTENT_TYPE, kind)], metrics.text())
}

/// Reads what only the database knows.
async fn look(state: &AppState) -> Result<()> {
    let row = query(
        "SELECT (SELECT count(*) FROM account.mail_job WHERE next_attempt_at IS NOT NULL) AS queued, \
             (SELECT coalesce(extract(epoch FROM to_timestamp($1::bigint / 1000.0) - min(created_at)), \
                 0)::bigint FROM account.mail_job WHERE next_attempt_at IS NOT NULL) AS oldest_s, \
             (SELECT count(*) FROM listing.server WHERE moderation = 1) AS flagged",
    )
    .bind(state.clock.unix_ms())
    .fetch_one(&state.pool)
    .await?;
    let metrics = &state.metrics;
    metrics.mail_queued.set(row.try_get("queued")?);
    metrics.mail_oldest_s.set(row.try_get("oldest_s")?);
    metrics.servers_flagged.set(row.try_get("flagged")?);
    Ok(())
}

#[cfg(test)]
mod tests;
