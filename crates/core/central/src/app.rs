//! Service state and the single HTTP router.
//!
//! [`AppState`] holds the one connection pool, the signing keys, the clock,
//! the in-process limiters and the mailer shared by the four bounded contexts
//! (services.md §2). [`build_router`] mounts the four context routers and the
//! unauthenticated `/v1/healthz` and `/v1/signing-keys` routes.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use serde::Serialize;
use sha2::{Digest, Sha256};
use sixm_telemetry::clock::{Clock, SystemClock};
use sixm_telemetry::metrics::{Counter, Registry, names};
use sqlx_postgres::PgPool;
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

use crate::account::PasswordParams;
use crate::config::{ADMIN_TOKEN_BYTES, Config, DEFAULT_MAX_AUTH_BODY_BYTES};
use crate::signing::SigningKeys;
use crate::{account, db, license, listing, session, ticket};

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
    pub(crate) keys: SigningKeys,
    pub(crate) clock: Arc<dyn Clock>,
    /// Argon2id parameters shared by every password hash and verification.
    pub(crate) password_params: PasswordParams,
    /// Cap on auth request bodies in bytes (services.md §8).
    pub(crate) max_auth_body_bytes: usize,
    /// Bounds concurrent argon2 work to `2 x cores` (services.md §3).
    pub(crate) hash_semaphore: Arc<Semaphore>,
    /// SHA-256 of the admin token; without one, every admin route refuses.
    pub(crate) admin_token: Option<[u8; 32]>,
    /// Servers the sweeper took off the list.
    pub(crate) listings_expired: Counter,
    #[expect(dead_code, reason = "the limiter table lands with M8-009")]
    pub(crate) limiters: Limiters,
    #[expect(dead_code, reason = "the mail worker lands with M8-011")]
    pub(crate) mailer: Mailer,
    migrations_applied: Arc<AtomicBool>,
    health_error_logged: Arc<AtomicBool>,
}

impl AppState {
    /// Build state from configuration: connect, load signing keys and apply
    /// migrations on boot.
    ///
    /// A database outage or migration failure is logged once and leaves the
    /// process serving `/v1/healthz` with `503` rather than failing boot. The
    /// health probe retries the migrations and recovers once the database is
    /// reachable.
    pub async fn connect(config: &Config) -> crate::Result<Self> {
        let keys = SigningKeys::from_entries(&config.signing_keys)?;
        let admin_token = config.admin_token()?.map(Zeroizing::new);
        let boot = async {
            let pool = db::connect(config).await?;
            db::migrate(&pool).await?;
            Ok::<_, crate::Error>(pool)
        }
        .await;
        let (pool, migrations_applied, logged) = match boot {
            Ok(pool) => (pool, true, false),
            Err(error) => {
                tracing::error!(
                    event = "database_error",
                    error = %error,
                    "database unavailable or migrations failed; health checks report 503"
                );
                (db::lazy_pool(config)?, false, true)
            }
        };
        let state = Self {
            pool,
            keys,
            clock: Arc::new(SystemClock),
            password_params: PasswordParams::from_config(config),
            max_auth_body_bytes: config.max_auth_body_bytes,
            hash_semaphore: Arc::new(Semaphore::new(hash_semaphore_permits())),
            admin_token: None,
            listings_expired: listings_expired(),
            limiters: Limiters,
            mailer: Mailer,
            migrations_applied: Arc::new(AtomicBool::new(migrations_applied)),
            health_error_logged: Arc::new(AtomicBool::new(logged)),
        };
        match admin_token {
            Some(token) => state.with_admin_token(&token),
            None => Ok(state),
        }
    }

    /// Accept `token` on the admin routes. Without one they refuse every request.
    pub fn with_admin_token(mut self, token: &str) -> crate::Result<Self> {
        if token.len() < ADMIN_TOKEN_BYTES {
            return Err(crate::Error::InvalidConfig {
                field: "admin_token",
                reason: format!("needs at least {ADMIN_TOKEN_BYTES} characters"),
            });
        }
        self.admin_token = Some(Sha256::digest(token).into());
        Ok(self)
    }

    /// Build state from already-constructed parts, for tests and embedders.
    pub fn new(pool: PgPool, keys: SigningKeys, clock: Arc<dyn Clock>) -> Self {
        Self {
            pool,
            keys,
            clock,
            password_params: PasswordParams::default(),
            max_auth_body_bytes: DEFAULT_MAX_AUTH_BODY_BYTES,
            hash_semaphore: Arc::new(Semaphore::new(hash_semaphore_permits())),
            admin_token: None,
            listings_expired: listings_expired(),
            limiters: Limiters,
            mailer: Mailer,
            migrations_applied: Arc::new(AtomicBool::new(true)),
            health_error_logged: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Take silent servers off the master list from now on. Call it once, in the runtime that
    /// serves the router.
    pub fn spawn_sweeper(&self) {
        tokio::spawn(listing::sweep_forever(self.clone()));
    }

    fn migrations_state(&self) -> MigrationState {
        if self.migrations_applied.load(Ordering::Acquire) {
            MigrationState::Applied
        } else {
            MigrationState::Unavailable
        }
    }

    fn log_health_error(&self, error: &crate::Error, message: &'static str) {
        if !self.health_error_logged.swap(true, Ordering::Relaxed) {
            tracing::error!(event = "health_error", error = %error, "{message}");
        }
    }
}

/// The counter in a registry of its own; M8-022 exports it.
fn listings_expired() -> Counter {
    Registry::new()
        .counter(names::SERVICES_LISTINGS_EXPIRED_TOTAL)
        .expect("the metric table has it as a counter")
}

/// Concurrent argon2 operations allowed: `2 x cores`, at least one.
fn hash_semaphore_permits() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    cores.saturating_mul(2).max(1)
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    migrations: &'static str,
}

/// `GET /v1/healthz`: liveness plus migration state, with no version detail.
async fn healthz(State(state): State<AppState>) -> (StatusCode, Json<HealthResponse>) {
    if state.migrations_state() != MigrationState::Applied {
        match db::migrate(&state.pool).await {
            Ok(()) => {
                state.migrations_applied.store(true, Ordering::Release);
            }
            Err(error) => {
                state.log_health_error(
                    &error,
                    "health check failed: database unreachable or migrations failed",
                );
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(HealthResponse {
                        status: "unavailable",
                        migrations: MigrationState::Unavailable.as_str(),
                    }),
                );
            }
        }
    }
    match db::ping(&state.pool).await {
        Ok(()) => {
            state.health_error_logged.store(false, Ordering::Relaxed);
            (
                StatusCode::OK,
                Json(HealthResponse {
                    status: "ok",
                    migrations: MigrationState::Applied.as_str(),
                }),
            )
        }
        Err(error) => {
            state.log_health_error(&error, "health check failed: database unreachable");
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

/// `GET /v1/signing-keys`: the active public key list, `bitcode`-encoded as
/// [`sixm_security::KeyList`] for clients that were offline across a rotation.
async fn signing_keys(State(state): State<AppState>) -> Response {
    state.keys.key_list().encode().into_response()
}

/// Build the services router: health, signing keys and the four context routers.
pub fn build_router(state: AppState) -> Router {
    let max_auth_body_bytes = state.max_auth_body_bytes;
    Router::new()
        .route("/v1/healthz", get(healthz))
        .route("/v1/signing-keys", get(signing_keys))
        .merge(account::router(max_auth_body_bytes))
        .merge(session::router(max_auth_body_bytes))
        .merge(license::router(&state))
        .merge(ticket::router(max_auth_body_bytes))
        .merge(listing::router())
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Once};
    use std::time::Duration;

    use axum::body::{Body, to_bytes};
    use axum::http::{Method, Request, StatusCode};
    use sixm_telemetry::clock::VirtualClock;
    use sqlx_postgres::PgPoolOptions;
    use tokio::sync::Mutex;
    use tower::ServiceExt;

    use super::{AppState, build_router};
    use crate::config::Config;
    use crate::signing::SigningKeys;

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

    async fn get_healthz(app: axum::Router) -> (StatusCode, serde_json::Value) {
        let response = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v1/healthz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1024).await.unwrap();
        let body = serde_json::from_slice(&bytes).unwrap();
        (status, body)
    }

    // The log-dedup assertion runs under a process-global subscriber because
    // `cargo test` runs tests on shared threads and the callsite interest cache
    // is global; the lock keeps the other failing-probe tests out of the count.
    static HEALTH_ERROR_TEST_LOCK: Mutex<()> = Mutex::const_new(());
    static INSTALL_ERROR_COUNTER: Once = Once::new();
    static ERROR_EVENTS: AtomicUsize = AtomicUsize::new(0);

    struct ErrorCounter;

    impl tracing::Subscriber for ErrorCounter {
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            *metadata.level() == tracing::Level::ERROR
        }

        fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

        fn event(&self, _event: &tracing::Event<'_>) {
            ERROR_EVENTS.fetch_add(1, Ordering::Relaxed);
        }

        fn enter(&self, _span: &tracing::span::Id) {}

        fn exit(&self, _span: &tracing::span::Id) {}
    }

    fn install_error_counter() {
        INSTALL_ERROR_COUNTER.call_once(|| {
            tracing::subscriber::set_global_default(ErrorCounter)
                .expect("install error counter subscriber");
        });
    }

    #[tokio::test]
    async fn healthz_route_reports_503_without_database() {
        let _guard = HEALTH_ERROR_TEST_LOCK.lock().await;
        let app = build_router(test_state(dead_pool()));
        let (status, body) = get_healthz(app).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["status"], "unavailable");
        assert_eq!(body["migrations"], "unavailable");
        assert!(body.get("version").is_none(), "{body}");
        assert_eq!(body.as_object().unwrap().len(), 2, "{body}");
    }

    #[tokio::test]
    async fn healthz_route_reports_migration_state_unavailable() {
        let _guard = HEALTH_ERROR_TEST_LOCK.lock().await;
        let state = test_state(dead_pool());
        state.migrations_applied.store(false, Ordering::Relaxed);
        let app = build_router(state);
        let (status, body) = get_healthz(app).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["status"], "unavailable");
        assert_eq!(body["migrations"], "unavailable");
    }

    #[tokio::test]
    async fn healthz_repeated_failing_probes_log_only_one_error() {
        let _guard = HEALTH_ERROR_TEST_LOCK.lock().await;
        install_error_counter();
        ERROR_EVENTS.store(0, Ordering::Relaxed);
        let app = build_router(test_state(dead_pool()));
        for _ in 0..3 {
            let (status, body) = get_healthz(app.clone()).await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(body["status"], "unavailable");
            assert_eq!(body["migrations"], "unavailable");
        }
        assert_eq!(ERROR_EVENTS.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn healthz_retries_migrations_and_recovers() {
        let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
            eprintln!(
                "SIXM_TEST_DATABASE_URL is not set; skipping healthz_retries_migrations_and_recovers"
            );
            return;
        };
        let config = Config {
            database_url,
            pool_size: 2,
            ..Config::default()
        };
        let pool = crate::db::lazy_pool(&config).expect("build test pool");
        let state = test_state(pool);
        state.migrations_applied.store(false, Ordering::Relaxed);
        let observer = state.clone();
        let app = build_router(state);

        let (status, body) = get_healthz(app.clone()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["status"], "ok");
        assert_eq!(body["migrations"], "applied");
        assert!(body.get("version").is_none(), "{body}");
        assert!(observer.migrations_applied.load(Ordering::Acquire));

        let (status, body) = get_healthz(app).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["migrations"], "applied");
    }
}
