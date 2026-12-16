//! PostgreSQL pool construction and embedded migrations.
//!
//! Migrations are embedded at compile time and run through the sqlx migrator.
//! If the database is down at boot, the failure is logged once, a lazy pool is
//! kept for later requests, and `/v1/healthz` reports `503` instead of aborting
//! the process; the health probe retries the migrations until they succeed.

use std::borrow::Cow;
use std::time::Duration;

use sqlx_core::connection::Connection;
use sqlx_core::migrate::{Migration, MigrationType, Migrator};
use sqlx_postgres::{PgConnection, PgPool, PgPoolOptions};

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
    migrator().run(pool).await?;
    Ok(())
}

/// Build the migrator from the migration scripts embedded in the binary.
///
/// This is the `sqlx::migrate!` result without the `sqlx` facade or proc-macro
/// crate: the facade's `migrate` feature pulls the MySQL and SQLite drivers into
/// `Cargo.lock`, and `sqlx-macros` is only a build-time convenience. Keep this
/// list in step with `migrations/` (`<version>_<description>.sql`).
fn migrator() -> Migrator {
    Migrator {
        migrations: Cow::Owned(vec![Migration::new(
            1,
            Cow::Borrowed("account"),
            MigrationType::Simple,
            Cow::Borrowed(include_str!("../migrations/0001_account.sql")),
            false,
        )]),
        ..Migrator::DEFAULT
    }
}

/// Check that the pool can answer a trivial query.
pub(crate) async fn ping(pool: &PgPool) -> Result<()> {
    sqlx_core::query::query("SELECT 1").execute(pool).await?;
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
        sqlx_core::raw_sql::raw_sql(sql)
            .execute(&pool)
            .await
            .expect("first direct 0001_account.sql apply");
        sqlx_core::raw_sql::raw_sql(sql)
            .execute(&pool)
            .await
            .expect("second direct 0001_account.sql apply");
    }
}
