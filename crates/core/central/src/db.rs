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
    let migration = |version, name: &'static str, sql: &'static str| {
        Migration::new(
            version,
            Cow::Borrowed(name),
            MigrationType::Simple,
            Cow::Borrowed(sql),
            false,
        )
    };
    Migrator {
        migrations: Cow::Owned(vec![
            migration(1, "account", include_str!("../migrations/0001_account.sql")),
            migration(2, "session", include_str!("../migrations/0002_session.sql")),
            migration(3, "license", include_str!("../migrations/0003_license.sql")),
            migration(4, "listing", include_str!("../migrations/0004_listing.sql")),
            migration(5, "ticket", include_str!("../migrations/0005_ticket.sql")),
            migration(6, "mail", include_str!("../migrations/0006_mail.sql")),
            migration(
                7,
                "retention",
                include_str!("../migrations/0007_retention.sql"),
            ),
            migration(8, "report", include_str!("../migrations/0008_report.sql")),
            migration(
                9,
                "moderation",
                include_str!("../migrations/0009_moderation.sql"),
            ),
            migration(
                10,
                "open_servers",
                include_str!("../migrations/0010_open_servers.sql"),
            ),
        ]),
        // A rollback is the previous binary on a database that a newer one has migrated. Migrations
        // only add, so it works on it.
        ignore_missing: true,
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
    use super::{connect, migrate, migrator};
    use crate::config::Config;

    #[tokio::test]
    async fn a_binary_of_before_starts_on_a_database_that_a_newer_one_migrated() {
        let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
            eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping the rollback test");
            return;
        };
        let config = Config {
            database_url,
            pool_size: 2,
            ..Config::default()
        };
        let pool = connect(&config).await.expect("connect test pool");
        migrate(&pool).await.expect("migrations");
        let newer = "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
                     VALUES (9999, 'of a newer release', true, ''::bytea, 0) ON CONFLICT DO NOTHING";
        sqlx_core::raw_sql::raw_sql(newer)
            .execute(&pool)
            .await
            .expect("inserted");
        let result = migrate(&pool).await;
        sqlx_core::raw_sql::raw_sql("DELETE FROM _sqlx_migrations WHERE version = 9999")
            .execute(&pool)
            .await
            .expect("deleted");
        result.expect("the migration that this build does not know is left alone");
    }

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

        // Each schema itself is idempotent if applied directly twice.
        for migration in migrator().iter() {
            for _ in 0..2 {
                sqlx_core::raw_sql::raw_sql(&migration.sql)
                    .execute(&pool)
                    .await
                    .unwrap_or_else(|error| panic!("{}: {error}", migration.description));
            }
        }
    }
}
