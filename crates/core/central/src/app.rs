//! Service state and the single HTTP router.
//!
//! [`AppState`] holds the one connection pool, the signing keys, the clock,
//! the in-process limiters and the mailer shared by the four bounded contexts
//! (services.md §2). [`build_router`] mounts the four context routers and the
//! unauthenticated `/v1/healthz` probe.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Json;
use axum::routing::get;
use serde::Serialize;
use sixm_telemetry::clock::{Clock, SystemClock};
use sqlx::PgPool;

use crate::config::Config;
use crate::signing::SigningKeys;
use crate::{account, db, license, listing, session};

/// Whether the migrations applied on boot are in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MigrationState {
    Applied,
    Unavailable,
}

impl MigrationState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Unavailable => "unavailable",
        }
    }
}

/// Placeholder for the in-process route limiters added by M8-009.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Limiters;

/// Placeholder for the outbound mail worker added by M8-011.
#[derive(Clone, Debug, Default)]
pub(crate) struct Mailer;

/// Shared state mounted into every route.
#[derive(Clone)]
pub struct AppState {
    pub(crate) pool: PgPool,
    #[expect(
        dead_code,
        reason = "used by the context handlers added in M8-002 onward"
    )]
    pub(crate) keys: SigningKeys,
    #[expect(
        dead_code,
        reason = "used by the context handlers added in M8-002 onward"
    )]
    pub(crate) clock: Arc<dyn Clock>,
    #[expect(dead_code, reason = "the limiter table lands with M8-009")]
    pub(crate) limiters: Limiters,
    #[expect(dead_code, reason = "the mail worker lands with M8-011")]
    pub(crate) mailer: Mailer,
    migrations: MigrationState,
    health_error_logged: Arc<AtomicBool>,
}

impl AppState {
    /// Build state from configuration: connect, load signing keys and apply
    /// migrations on boot.
    ///
    /// A database outage or migration failure is logged once and leaves the
    /// process serving `/v1/healthz` with `503` rather than failing boot.
    pub async fn connect(config: &Config) -> crate::Result<Self> {
        let keys = SigningKeys::from_entries(&config.signing_keys)?;
        let boot = async {
            let pool = db::connect(config).await?;
            db::migrate(&pool).await?;
            Ok::<_, crate::Error>(pool)
        }
        .await;
        let (pool, migrations, logged) = match boot {
            Ok(pool) => (pool, MigrationState::Applied, false),
            Err(error) => {
                tracing::error!(
                    event = "database_error",
                    error = %error,
                    "database unavailable or migrations failed; health checks report 503"
                );
                (db::lazy_pool(config)?, MigrationState::Unavailable, true)
            }
        };
        Ok(Self {
            pool,
            keys,
            clock: Arc::new(SystemClock),
            limiters: Limiters,
            mailer: Mailer,
            migrations,
            health_error_logged: Arc::new(AtomicBool::new(logged)),
        })
    }

    /// Build state from already-constructed parts, for tests and embedders.
    pub fn new(pool: PgPool, keys: SigningKeys, clock: Arc<dyn Clock>) -> Self {
        Self {
            pool,
            keys,
            clock,
            limiters: Limiters,
            mailer: Mailer,
            migrations: MigrationState::Applied,
            health_error_logged: Arc::new(AtomicBool::new(false)),
        }
    }
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    migrations: &'static str,
}

/// `GET /v1/healthz`: liveness plus migration state, with no version detail.
async fn healthz(State(state): State<AppState>) -> (StatusCode, Json<HealthResponse>) {
    if state.migrations != MigrationState::Applied {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(HealthResponse {
                status: "unavailable",
                migrations: state.migrations.as_str(),
            }),
        );
    }
    match db::ping(&state.pool).await {
        Ok(()) => {
            state.health_error_logged.store(false, Ordering::Relaxed);
            (
                StatusCode::OK,
                Json(HealthResponse {
                    status: "ok",
                    migrations: state.migrations.as_str(),
                }),
            )
        }
        Err(error) => {
            if !state.health_error_logged.swap(true, Ordering::Relaxed) {
                tracing::error!(
                    event = "health_error",
                    error = %error,
                    "health check failed: database unreachable"
                );
            }
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(HealthResponse {
                    status: "unavailable",
                    migrations: MigrationState::Unavailable.as_str(),
                }),
            )
        }
    }
}

/// Build the services router: health plus the four bounded-context routers.
pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/v1/healthz", get(healthz))
        .merge(account::router())
        .merge(session::router())
        .merge(license::router())
        .merge(listing::router())
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use axum::extract::State;
    use axum::http::StatusCode;
    use sixm_telemetry::clock::VirtualClock;
    use sqlx::postgres::PgPoolOptions;

    use super::{AppState, healthz};
    use crate::signing::SigningKeys;

    #[tokio::test]
    async fn healthz_reports_503_without_database() {
        let pool = PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_millis(50))
            .connect_lazy("postgres://sixm:sixm@127.0.0.1:1/sixm_services")
            .unwrap();
        let state = AppState::new(
            pool,
            SigningKeys::empty(),
            Arc::new(VirtualClock::new(0, 0)),
        );
        let (status, body) = healthz(State(state)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body.0.status, "unavailable");
        assert_eq!(body.0.migrations, "unavailable");
    }

    #[tokio::test]
    async fn healthz_reports_migration_state_unavailable() {
        let pool = PgPoolOptions::new()
            .connect_lazy("postgres://sixm:sixm@127.0.0.1:1/sixm_services")
            .unwrap();
        let mut state = AppState::new(
            pool,
            SigningKeys::empty(),
            Arc::new(VirtualClock::new(0, 0)),
        );
        state.migrations = super::MigrationState::Unavailable;
        let (status, body) = healthz(State(state)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body.0.migrations, "unavailable");
    }
}
