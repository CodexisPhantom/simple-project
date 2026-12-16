//! PostgreSQL pool construction and embedded migrations.
//!
//! Migrations run once on boot through `sqlx::migrate!`. If the database is
//! down at boot, the failure is logged once, a lazy pool is kept for later
//! requests, and `/v1/healthz` reports `503` instead of aborting the process.

use std::time::Duration;

use sqlx::postgres::{PgConnection, PgPoolOptions};
use sqlx::{Connection, PgPool};

use crate::config::Config;
use crate::error::Result;

/// Build a lazy PostgreSQL pool with the configured size and acquire timeout.
///
/// The pool does not open a connection until first use; the boot path uses
/// [`connect`] so a database outage fails fast and is logged once.
pub(crate) fn lazy_pool(config: &Config) -> Result<PgPool> {
    Ok(PgPoolOptions::new()
        .max_connections(config.pool_size)
        .acquire_timeout(Duration::from_millis(config.request_timeout_ms))
        .connect_lazy(&config.database_url)?)
}

/// Open a PostgreSQL pool after probing the database once, so a connection
/// refusal fails fast instead of waiting for the pool acquire timeout.
pub(crate) async fn connect(config: &Config) -> Result<PgPool> {
    let timeout_ms = config.request_timeout_ms;
    match tokio::time::timeout(
        Duration::from_millis(timeout_ms),
        PgConnection::connect(&config.database_url),
    )
    .await
    {
        Ok(result) => {
            drop(result?);
        }
        Err(_) => return Err(crate::Error::DatabaseTimeout { timeout_ms }),
    }
    lazy_pool(config)
}

/// Apply every embedded migration in `migrations/` to `pool`.
pub(crate) async fn migrate(pool: &PgPool) -> Result<()> {
    sqlx::migrate!("./migrations").run(pool).await?;
    Ok(())
}

/// Check that the pool can answer a trivial query.
pub(crate) async fn ping(pool: &PgPool) -> Result<()> {
    sqlx::query("SELECT 1").execute(pool).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{connect, migrate};
    use crate::config::Config;

    #[tokio::test]
    async fn migrations_are_idempotent() {
        let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
            eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping migrations_are_idempotent");
            return;
        };
        let config = Config {
            database_url,
            pool_size: 2,
            ..Config::default()
        };
        let pool = connect(&config).await.expect("connect test pool");

        // The embedded migrator runs cleanly twice on the same database.
        migrate(&pool).await.expect("first migration run");
        migrate(&pool).await.expect("second migration run");

        // The account schema itself is idempotent if applied directly twice.
        let sql = include_str!("../migrations/0001_account.sql");
        sqlx::raw_sql(sql)
            .execute(&pool)
            .await
            .expect("first direct 0001_account.sql apply");
        sqlx::raw_sql(sql)
            .execute(&pool)
            .await
            .expect("second direct 0001_account.sql apply");
    }
}
