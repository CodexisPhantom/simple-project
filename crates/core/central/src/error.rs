//! The one error type of `sixm-central`.

use std::path::PathBuf;

use thiserror::Error;

/// Errors returned by fallible `sixm-central` operations.
#[derive(Debug, Error)]
pub enum Error {
    /// An underlying I/O operation failed.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// A config file does not exist.
    #[error("config file not found: {}", path.display())]
    ConfigNotFound {
        /// The path passed to config loading.
        path: PathBuf,
    },
    /// A config file exists but could not be read.
    #[error("failed to read config {}: {source}", path.display())]
    ConfigRead {
        /// The path passed to config loading.
        path: PathBuf,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// A config file is not valid TOML or not a valid config.
    #[error("invalid config {} at line {line}, column {column}: {source}", path.display())]
    ConfigParse {
        /// The path the text was read from.
        path: PathBuf,
        /// One-based line of the TOML error.
        line: usize,
        /// One-based column of the TOML error.
        column: usize,
        /// The TOML deserialization error.
        #[source]
        source: Box<toml::de::Error>,
    },
    /// A config field failed validation or an environment override.
    #[error("invalid config value for {field}: {reason}")]
    InvalidConfig {
        /// The field that failed.
        field: &'static str,
        /// Why the value was refused.
        reason: String,
    },
    /// A signing key entry is not usable.
    #[error("invalid signing key for kid {kid}: {reason}")]
    SigningKey {
        /// The key id the entry named.
        kid: u16,
        /// Why the entry was refused.
        reason: String,
    },
    /// No signing key exists for the requested key id.
    #[error("no signing key with kid {0}")]
    UnknownKeyId(u16),
    /// Signing was requested from an empty key set.
    #[error("no signing key configured")]
    NoSigningKey,
    /// An Ed25519 key or signature failed verification.
    #[error("signature verification failed: {0}")]
    Signature(String),
    /// A PostgreSQL operation failed.
    #[error("database error: {0}")]
    Database(#[from] sqlx_core::Error),
    /// Opening the initial PostgreSQL connection exceeded the request timeout.
    #[error("database connection timed out after {timeout_ms} ms")]
    DatabaseTimeout {
        /// The configured timeout in milliseconds.
        timeout_ms: u64,
    },
    /// Applying embedded migrations failed.
    #[error("database migration failed: {0}")]
    Migrate(#[from] sqlx_core::migrate::MigrateError),
    /// Hashing or parsing an argon2id credential failed.
    #[error("password hash error: {0}")]
    PasswordHash(String),
    /// No certificate was to be had, or one is not usable.
    #[error("certificate error: {0}")]
    Certificate(String),
    /// A supplied password does not match the stored argon2id hash.
    #[error("password verification failed")]
    PasswordMismatch,
}

/// The result type used by fallible `sixm-central` operations.
pub type Result<T> = std::result::Result<T, Error>;
