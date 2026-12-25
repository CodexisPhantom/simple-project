//! Services configuration: defaults, TOML `[services]` table and `SIXM_SERVICES_*` overrides.
//!
//! The shared `config.toml` is owned by the binaries; this crate reads only its
//! `[services]` table so the [log] settings used by `sixm-common` stay in the
//! same file. Values missing from the file fall back to the documented
//! constants below, and the environment beats the file (services.md §2, §8).

use std::collections::BTreeSet;
use std::fmt;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use sixm_security::RegisteredKid;
use sixm_telemetry::Role;
use zeroize::Zeroizing;

use crate::moderation::RESERVED_NAMES;
use crate::tls::Tls;
use crate::{Error, Result};

/// Default HTTP bind address: loopback port 8080 for local development.
pub const DEFAULT_BIND_ADDR: &str = "127.0.0.1:8080";
/// The ACME server that gives certificates unless the config names another: Let's Encrypt.
pub const DEFAULT_ACME_DIRECTORY: &str = "https://acme-v02.api.letsencrypt.org/directory";
/// Default PostgreSQL connection URL for local development.
pub const DEFAULT_DATABASE_URL: &str = "postgres://sixm:sixm@127.0.0.1:5432/sixm_services";
/// Default maximum PostgreSQL pool connections for the single-instance v1 deployment.
pub const DEFAULT_POOL_SIZE: u32 = 10;
/// Upper bound accepted for the PostgreSQL pool size.
pub const MAX_POOL_SIZE: u32 = 64;
/// Default source of the 32-byte admin token: an environment variable, never the config file.
pub const DEFAULT_ADMIN_TOKEN_ENV: &str = "SIXM_SERVICES_ADMIN_TOKEN";
/// Default name of the environment variable that carries the key for the mail provider.
pub const DEFAULT_MAIL_API_KEY_ENV: &str = "SIXM_SERVICES_MAIL_API_KEY";
/// Admin token length in bytes (services.md §5).
pub const ADMIN_TOKEN_BYTES: usize = 32;
/// Default mail provider HTTPS endpoint: unset until the provider is selected (M8-011).
pub const DEFAULT_MAIL_PROVIDER_ENDPOINT: Option<&str> = None;
/// Default HTTP request timeout in milliseconds (services.md §8).
pub const DEFAULT_REQUEST_TIMEOUT_MS: u64 = 5_000;
/// Default cap on auth request bodies in bytes: 1 KiB (services.md §8).
pub const DEFAULT_MAX_AUTH_BODY_BYTES: usize = 1024;
/// Default cap on heartbeat request bodies in bytes: 512 B (services.md §6.2).
pub const DEFAULT_MAX_HEARTBEAT_BODY_BYTES: usize = 512;
/// Size of an Ed25519 seed or public key in bytes (services.md §3.1).
pub const ED25519_KEY_BYTES: usize = 32;
/// Default Argon2id memory cost in KiB (64 MiB, services.md §3).
pub const DEFAULT_ARGON2_MEMORY_KIB: u32 = 64 * 1024;
/// Default Argon2id time cost in iterations (services.md §3).
pub const DEFAULT_ARGON2_ITERATIONS: u32 = 3;
/// Default Argon2id parallelism in lanes (services.md §3).
pub const DEFAULT_ARGON2_PARALLELISM: u32 = 1;

/// One services Ed25519 signing key entry loaded from configuration.
#[derive(Clone, PartialEq, Eq)]
pub struct SigningKeyEntry {
    /// The 16-bit key id (`kid`) carried by signed artifacts.
    pub kid: u16,
    /// The 32-byte Ed25519 secret seed, zeroized on drop.
    pub secret: Zeroizing<[u8; ED25519_KEY_BYTES]>,
}

impl fmt::Debug for SigningKeyEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SigningKeyEntry")
            .field("kid", &self.kid)
            .field("secret", &"<redacted>")
            .finish()
    }
}

/// Services configuration with documented defaults.
#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    /// HTTP listen address.
    pub bind: SocketAddr,
    /// Where `GET /metrics` is, for whoever watches the services, or `None` for nowhere. Anybody who
    /// reaches it can read it, so not an address of the internet.
    pub metrics_bind: Option<SocketAddr>,
    /// The name the services are reached at. With one, `bind` speaks TLS with a certificate for it
    /// from the ACME server; without one, plain HTTP, for development.
    pub domain: Option<String>,
    /// The directory of the ACME server.
    pub acme_directory: String,
    /// The root of an ACME server that the system does not trust, such as a test one.
    pub acme_ca_file: Option<PathBuf>,
    /// Where the account and the certificate are kept, or `None` for `tls` in the data folder.
    pub tls_dir: Option<PathBuf>,
    /// PostgreSQL connection URL (contains a password; `Debug` redacts it).
    pub database_url: String,
    /// Maximum PostgreSQL pool connections.
    pub pool_size: u32,
    /// Ed25519 signing keys indexed by `kid`.
    pub signing_keys: Vec<SigningKeyEntry>,
    /// Environment variable holding the admin token (never its value).
    pub admin_token_env: String,
    /// Mail provider HTTPS API endpoint, or `None` when mail is not configured.
    pub mail_provider_endpoint: Option<String>,
    /// The sender of every mail, for example `SixM <no-reply@example.net>`; the provider needs one.
    pub mail_from: Option<String>,
    /// Environment variable holding the key for the mail provider (never its value).
    pub mail_api_key_env: String,
    /// Folder for diagnostics reports, or `None` when these services take none.
    pub reports_dir: Option<PathBuf>,
    /// Names that no server on the master list may have. Case, spaces and punctuation do not count.
    pub reserved_names: Vec<String>,
    /// Request timeout in milliseconds (services.md §8).
    pub request_timeout_ms: u64,
    /// Cap on auth request bodies in bytes.
    pub max_auth_body_bytes: usize,
    /// Cap on heartbeat request bodies in bytes.
    pub max_heartbeat_body_bytes: usize,
    /// Argon2id memory cost in KiB (services.md §3).
    pub argon2_memory_kib: u32,
    /// Argon2id time cost in iterations (services.md §3).
    pub argon2_iterations: u32,
    /// Argon2id parallelism in lanes (services.md §3).
    pub argon2_parallelism: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            // Kept in lockstep with DEFAULT_BIND_ADDR by `defaults_parse`.
            bind: DEFAULT_BIND_ADDR
                .parse()
                .unwrap_or(SocketAddr::from(([127, 0, 0, 1], 8080))),
            metrics_bind: None,
            domain: None,
            acme_directory: DEFAULT_ACME_DIRECTORY.to_owned(),
            acme_ca_file: None,
            tls_dir: None,
            database_url: DEFAULT_DATABASE_URL.to_owned(),
            pool_size: DEFAULT_POOL_SIZE,
            signing_keys: Vec::new(),
            admin_token_env: DEFAULT_ADMIN_TOKEN_ENV.to_owned(),
            mail_provider_endpoint: DEFAULT_MAIL_PROVIDER_ENDPOINT.map(str::to_owned),
            mail_from: None,
            mail_api_key_env: DEFAULT_MAIL_API_KEY_ENV.to_owned(),
            reports_dir: None,
            reserved_names: RESERVED_NAMES.map(str::to_owned).into(),
            request_timeout_ms: DEFAULT_REQUEST_TIMEOUT_MS,
            max_auth_body_bytes: DEFAULT_MAX_AUTH_BODY_BYTES,
            max_heartbeat_body_bytes: DEFAULT_MAX_HEARTBEAT_BODY_BYTES,
            argon2_memory_kib: DEFAULT_ARGON2_MEMORY_KIB,
            argon2_iterations: DEFAULT_ARGON2_ITERATIONS,
            argon2_parallelism: DEFAULT_ARGON2_PARALLELISM,
        }
    }
}

impl fmt::Debug for Config {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Config")
            .field("bind", &self.bind)
            .field("metrics_bind", &self.metrics_bind)
            .field("domain", &self.domain)
            .field("acme_directory", &self.acme_directory)
            .field("acme_ca_file", &self.acme_ca_file)
            .field("tls_dir", &self.tls_dir)
            .field("database_url", &"<redacted>")
            .field("pool_size", &self.pool_size)
            .field("signing_keys", &self.signing_keys)
            .field("admin_token_env", &self.admin_token_env)
            .field("mail_provider_endpoint", &self.mail_provider_endpoint)
            .field("mail_from", &self.mail_from)
            .field("mail_api_key_env", &self.mail_api_key_env)
            .field("reports_dir", &self.reports_dir)
            .field("reserved_names", &self.reserved_names)
            .field("request_timeout_ms", &self.request_timeout_ms)
            .field("max_auth_body_bytes", &self.max_auth_body_bytes)
            .field("max_heartbeat_body_bytes", &self.max_heartbeat_body_bytes)
            .field("argon2_memory_kib", &self.argon2_memory_kib)
            .field("argon2_iterations", &self.argon2_iterations)
            .field("argon2_parallelism", &self.argon2_parallelism)
            .finish()
    }
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
struct FileConfig {
    services: Option<FileServicesConfig>,
}

/// Raw `[services]` fields before defaults are filled in. Unknown keys in the
/// services table are an error so a typo cannot silently keep a default.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
struct FileServicesConfig {
    bind: Option<SocketAddr>,
    metrics_bind: Option<SocketAddr>,
    domain: Option<String>,
    acme_directory: Option<String>,
    acme_ca_file: Option<PathBuf>,
    tls_dir: Option<PathBuf>,
    database_url: Option<String>,
    pool_size: Option<u32>,
    signing_keys: Option<Vec<FileSigningKey>>,
    admin_token_env: Option<String>,
    mail_provider_endpoint: Option<String>,
    mail_from: Option<String>,
    mail_api_key_env: Option<String>,
    reports_dir: Option<PathBuf>,
    reserved_names: Option<Vec<String>>,
    request_timeout_ms: Option<u64>,
    max_auth_body_bytes: Option<usize>,
    max_heartbeat_body_bytes: Option<usize>,
    argon2_memory_kib: Option<u32>,
    argon2_iterations: Option<u32>,
    argon2_parallelism: Option<u32>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct FileSigningKey {
    kid: u16,
    secret: String,
}

impl Config {
    /// The role default config path: `<data_dir(role)>/config.toml`.
    pub fn default_path(role: Role) -> PathBuf {
        sixm_telemetry::paths::data_dir(role).join("config.toml")
    }

    /// Load config from `path`, then apply `SIXM_SERVICES_*` overrides from the
    /// real environment.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|source| {
            if source.kind() == std::io::ErrorKind::NotFound {
                Error::ConfigNotFound {
                    path: path.to_path_buf(),
                }
            } else {
                Error::ConfigRead {
                    path: path.to_path_buf(),
                    source,
                }
            }
        })?;
        let config = Self::from_toml_str(&text, path)?;
        config.with_env_overrides()
    }

    /// Where the certificate comes from, if these services speak TLS.
    pub fn tls(&self) -> Option<Tls> {
        Some(Tls {
            domain: self.domain.clone()?,
            directory: self.acme_directory.clone(),
            ca_file: self.acme_ca_file.clone(),
            folder: self
                .tls_dir
                .clone()
                .unwrap_or_else(|| sixm_telemetry::paths::data_dir(Role::Services).join("tls")),
        })
    }

    /// Apply environment overrides from the real environment.
    pub fn with_env_overrides(mut self) -> Result<Self> {
        self.apply_env_overrides_from(|name| std::env::var(name).ok())?;
        Ok(self)
    }

    fn apply_env_overrides_from(&mut self, get: impl Fn(&str) -> Option<String>) -> Result<()> {
        if let Some(value) = non_empty(get("SIXM_SERVICES_BIND")) {
            self.bind = value.parse().map_err(|_| Error::InvalidConfig {
                field: "bind",
                reason: format!("invalid socket address `{value}`"),
            })?;
        }
        if let Some(value) = non_empty(get("SIXM_SERVICES_METRICS_BIND")) {
            let address = value.parse().map_err(|_| Error::InvalidConfig {
                field: "metrics_bind",
                reason: format!("invalid socket address `{value}`"),
            })?;
            self.metrics_bind = Some(address);
        }
        if let Some(value) = database_url_from_env(&get) {
            self.database_url = value;
        }
        if let Some(value) = non_empty(get("SIXM_SERVICES_POOL_SIZE")) {
            self.pool_size = value.parse().map_err(|_| Error::InvalidConfig {
                field: "pool_size",
                reason: format!("invalid integer `{value}`"),
            })?;
        }
        if let Some(value) = non_empty(get("SIXM_SERVICES_ADMIN_TOKEN_ENV")) {
            self.admin_token_env = value;
        }
        if let Some(value) = non_empty(get("SIXM_SERVICES_MAIL_PROVIDER_ENDPOINT")) {
            self.mail_provider_endpoint = Some(value);
        }
        if let Some(value) = non_empty(get("SIXM_SERVICES_MAIL_FROM")) {
            self.mail_from = Some(value);
        }
        if let Some(value) = non_empty(get("SIXM_SERVICES_MAIL_API_KEY_ENV")) {
            self.mail_api_key_env = value;
        }
        if let Some(value) = non_empty(get("SIXM_SERVICES_REPORTS_DIR")) {
            self.reports_dir = Some(value.into());
        }
        if let Some(value) = non_empty(get("SIXM_SERVICES_REQUEST_TIMEOUT_MS")) {
            self.request_timeout_ms = value.parse().map_err(|_| Error::InvalidConfig {
                field: "request_timeout_ms",
                reason: format!("invalid integer `{value}`"),
            })?;
        }
        if let Some(value) = non_empty(get("SIXM_SERVICES_MAX_AUTH_BODY_BYTES")) {
            self.max_auth_body_bytes = value.parse().map_err(|_| Error::InvalidConfig {
                field: "max_auth_body_bytes",
                reason: format!("invalid integer `{value}`"),
            })?;
        }
        if let Some(value) = non_empty(get("SIXM_SERVICES_MAX_HEARTBEAT_BODY_BYTES")) {
            self.max_heartbeat_body_bytes = value.parse().map_err(|_| Error::InvalidConfig {
                field: "max_heartbeat_body_bytes",
                reason: format!("invalid integer `{value}`"),
            })?;
        }
        if let Some(value) = non_empty(get("SIXM_SERVICES_ARGON2_MEMORY_KIB")) {
            self.argon2_memory_kib = value.parse().map_err(|_| Error::InvalidConfig {
                field: "argon2_memory_kib",
                reason: format!("invalid integer `{value}`"),
            })?;
        }
        if let Some(value) = non_empty(get("SIXM_SERVICES_ARGON2_ITERATIONS")) {
            self.argon2_iterations = value.parse().map_err(|_| Error::InvalidConfig {
                field: "argon2_iterations",
                reason: format!("invalid integer `{value}`"),
            })?;
        }
        if let Some(value) = non_empty(get("SIXM_SERVICES_ARGON2_PARALLELISM")) {
            self.argon2_parallelism = value.parse().map_err(|_| Error::InvalidConfig {
                field: "argon2_parallelism",
                reason: format!("invalid integer `{value}`"),
            })?;
        }
        self.validate()
    }

    /// Read the admin token from the configured environment source. The token
    /// is never read from the config file and must not be logged.
    pub fn admin_token(&self) -> Result<Option<String>> {
        secret_from_env("admin_token_env", &self.admin_token_env)
    }

    /// Read the key for the mail provider, under the same rules as [`admin_token`](Self::admin_token).
    pub(crate) fn mail_api_key(&self) -> Result<Option<Zeroizing<String>>> {
        let key = secret_from_env("mail_api_key_env", &self.mail_api_key_env)?;
        Ok(key.map(Zeroizing::new))
    }

    fn from_toml_str(text: &str, path: &Path) -> Result<Self> {
        let file: FileConfig = toml::from_str(text).map_err(|source| {
            let (line, column) = source
                .span()
                .map(|span| line_and_column(text, span.start))
                .unwrap_or((1, 1));
            Error::ConfigParse {
                path: path.to_path_buf(),
                line,
                column,
                source: Box::new(source),
            }
        })?;
        let mut config = Self::default();
        if let Some(services) = file.services {
            if let Some(bind) = services.bind {
                config.bind = bind;
            }
            if let Some(database_url) = services.database_url {
                config.database_url = database_url;
            }
            if let Some(pool_size) = services.pool_size {
                config.pool_size = pool_size;
            }
            if let Some(signing_keys) = services.signing_keys {
                config.signing_keys = signing_keys
                    .into_iter()
                    .map(parse_signing_key)
                    .collect::<Result<Vec<_>>>()?;
            }
            if let Some(admin_token_env) = services.admin_token_env {
                config.admin_token_env = admin_token_env;
            }
            if let Some(mail_provider_endpoint) = services.mail_provider_endpoint {
                config.mail_provider_endpoint = Some(mail_provider_endpoint);
            }
            if let Some(mail_from) = services.mail_from {
                config.mail_from = Some(mail_from);
            }
            if let Some(mail_api_key_env) = services.mail_api_key_env {
                config.mail_api_key_env = mail_api_key_env;
            }
            config.reports_dir = services.reports_dir;
            config.metrics_bind = services.metrics_bind;
            config.domain = services.domain;
            if let Some(acme_directory) = services.acme_directory {
                config.acme_directory = acme_directory;
            }
            config.acme_ca_file = services.acme_ca_file;
            config.tls_dir = services.tls_dir;
            if let Some(reserved_names) = services.reserved_names {
                config.reserved_names = reserved_names;
            }
            if let Some(request_timeout_ms) = services.request_timeout_ms {
                config.request_timeout_ms = request_timeout_ms;
            }
            if let Some(max_auth_body_bytes) = services.max_auth_body_bytes {
                config.max_auth_body_bytes = max_auth_body_bytes;
            }
            if let Some(max_heartbeat_body_bytes) = services.max_heartbeat_body_bytes {
                config.max_heartbeat_body_bytes = max_heartbeat_body_bytes;
            }
            if let Some(argon2_memory_kib) = services.argon2_memory_kib {
                config.argon2_memory_kib = argon2_memory_kib;
            }
            if let Some(argon2_iterations) = services.argon2_iterations {
                config.argon2_iterations = argon2_iterations;
            }
            if let Some(argon2_parallelism) = services.argon2_parallelism {
                config.argon2_parallelism = argon2_parallelism;
            }
        }
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        if !(1..=MAX_POOL_SIZE).contains(&self.pool_size) {
            return Err(Error::InvalidConfig {
                field: "pool_size",
                reason: format!(
                    "must be between 1 and {MAX_POOL_SIZE}, got {}",
                    self.pool_size
                ),
            });
        }
        if !(self.database_url.starts_with("postgres://")
            || self.database_url.starts_with("postgresql://"))
        {
            return Err(Error::InvalidConfig {
                field: "database_url",
                reason: "must start with postgres:// or postgresql://".to_owned(),
            });
        }
        // The name of the certificate file, too.
        let is_name = |it: &String| {
            !it.is_empty()
                && !it.starts_with('.')
                && it
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b".-".contains(&byte))
        };
        if self.domain.as_ref().is_some_and(|it| !is_name(it)) {
            return Err(Error::InvalidConfig {
                field: "domain",
                reason: "must be a name, such as services.example.net".to_owned(),
            });
        }
        if !self.acme_directory.starts_with("https://") {
            return Err(Error::InvalidConfig {
                field: "acme_directory",
                reason: "must start with https://".to_owned(),
            });
        }
        if self.admin_token_env.trim().is_empty() {
            return Err(Error::InvalidConfig {
                field: "admin_token_env",
                reason: "must name an environment variable".to_owned(),
            });
        }
        if let Some(endpoint) = &self.mail_provider_endpoint {
            // The key and the codes of the mails go there.
            if !endpoint.starts_with("https://") {
                return Err(Error::InvalidConfig {
                    field: "mail_provider_endpoint",
                    reason: "must start with https://".to_owned(),
                });
            }
            if !self
                .mail_from
                .as_ref()
                .is_some_and(|from| from.contains('@'))
            {
                return Err(Error::InvalidConfig {
                    field: "mail_from",
                    reason: "must be an address when there is a mail provider".to_owned(),
                });
            }
        }
        if self.request_timeout_ms == 0 {
            return Err(Error::InvalidConfig {
                field: "request_timeout_ms",
                reason: "must be greater than zero".to_owned(),
            });
        }
        if self.max_auth_body_bytes == 0 {
            return Err(Error::InvalidConfig {
                field: "max_auth_body_bytes",
                reason: "must be greater than zero".to_owned(),
            });
        }
        if self.max_heartbeat_body_bytes == 0 {
            return Err(Error::InvalidConfig {
                field: "max_heartbeat_body_bytes",
                reason: "must be greater than zero".to_owned(),
            });
        }
        if self.argon2_parallelism == 0 {
            return Err(Error::InvalidConfig {
                field: "argon2_parallelism",
                reason: "must be at least 1".to_owned(),
            });
        }
        if self.argon2_iterations == 0 {
            return Err(Error::InvalidConfig {
                field: "argon2_iterations",
                reason: "must be at least 1".to_owned(),
            });
        }
        if u64::from(self.argon2_memory_kib) < u64::from(self.argon2_parallelism) * 8 {
            return Err(Error::InvalidConfig {
                field: "argon2_memory_kib",
                reason: "must be at least 8 KiB per lane".to_owned(),
            });
        }
        if self.argon2_parallelism > argon2::Params::MAX_P_COST {
            return Err(Error::InvalidConfig {
                field: "argon2_parallelism",
                reason: format!("must be at most {}", argon2::Params::MAX_P_COST),
            });
        }
        argon2::Params::new(
            self.argon2_memory_kib,
            self.argon2_iterations,
            self.argon2_parallelism,
            None,
        )
        .map_err(|error| Error::InvalidConfig {
            field: "argon2",
            reason: error.to_string(),
        })?;
        let mut kids = BTreeSet::new();
        for key in &self.signing_keys {
            if RegisteredKid(key.kid).is_reserved() {
                return Err(Error::InvalidConfig {
                    field: "signing_keys",
                    reason: format!("kid {} is reserved", key.kid),
                });
            }
            if !kids.insert(key.kid) {
                return Err(Error::InvalidConfig {
                    field: "signing_keys",
                    reason: format!("duplicate kid {}", key.kid),
                });
            }
        }
        Ok(())
    }
}

fn parse_signing_key(raw: FileSigningKey) -> Result<SigningKeyEntry> {
    let secret = decode_hex_key(&raw.secret).map_err(|reason| Error::SigningKey {
        kid: raw.kid,
        reason,
    })?;
    Ok(SigningKeyEntry {
        kid: raw.kid,
        secret,
    })
}

pub(crate) fn decode_hex_key(
    value: &str,
) -> std::result::Result<Zeroizing<[u8; ED25519_KEY_BYTES]>, String> {
    let bytes = value.trim().as_bytes();
    if bytes.len() != ED25519_KEY_BYTES * 2 {
        return Err(format!(
            "secret must be {} hex characters ({} bytes)",
            ED25519_KEY_BYTES * 2,
            ED25519_KEY_BYTES
        ));
    }
    let mut out = Zeroizing::new([0u8; ED25519_KEY_BYTES]);
    let (pairs, _) = bytes.as_chunks::<2>();
    for (index, pair) in pairs.iter().enumerate() {
        let high = hex_nibble(pair[0]).ok_or_else(|| "secret is not valid hex".to_owned())?;
        let low = hex_nibble(pair[1]).ok_or_else(|| "secret is not valid hex".to_owned())?;
        out[index] = (high << 4) | low;
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Reads a secret from the variable that a field names.
fn secret_from_env(field: &'static str, variable: &str) -> Result<Option<String>> {
    match std::env::var(variable) {
        Ok(value) => Ok(non_empty(Some(value))),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(Error::InvalidConfig {
            field,
            reason: format!("{variable} is not valid Unicode"),
        }),
    }
}

fn database_url_from_env(get: &impl Fn(&str) -> Option<String>) -> Option<String> {
    non_empty(get("SIXM_SERVICES_DATABASE_URL"))
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.is_empty())
}

fn line_and_column(text: &str, offset: usize) -> (usize, usize) {
    let prefix = &text[..offset.min(text.len())];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
    let column = prefix
        .rsplit_once('\n')
        .map_or(prefix.len() + 1, |(_, tail)| tail.len() + 1);
    (line, column)
}

#[cfg(test)]
mod tests {
    use super::{
        ADMIN_TOKEN_BYTES, Config, DEFAULT_ADMIN_TOKEN_ENV, DEFAULT_ARGON2_ITERATIONS,
        DEFAULT_ARGON2_MEMORY_KIB, DEFAULT_ARGON2_PARALLELISM, DEFAULT_BIND_ADDR,
        DEFAULT_DATABASE_URL, DEFAULT_MAIL_PROVIDER_ENDPOINT, DEFAULT_MAX_AUTH_BODY_BYTES,
        DEFAULT_MAX_HEARTBEAT_BODY_BYTES, DEFAULT_POOL_SIZE, DEFAULT_REQUEST_TIMEOUT_MS,
        ED25519_KEY_BYTES, MAX_POOL_SIZE, SigningKeyEntry,
    };
    use sixm_telemetry::Role;
    use std::path::{Path, PathBuf};
    use zeroize::Zeroizing;

    #[test]
    fn defaults_parse() {
        let path = Path::new("test.toml");
        let parsed = Config::from_toml_str("", path).unwrap();
        let defaults = Config::default();
        assert_eq!(parsed, defaults);

        assert_eq!(defaults.bind, DEFAULT_BIND_ADDR.parse().unwrap());
        assert_eq!(defaults.database_url, DEFAULT_DATABASE_URL);
        assert_eq!(defaults.pool_size, 10);
        assert_eq!(DEFAULT_POOL_SIZE, 10);
        assert_eq!(MAX_POOL_SIZE, 64);
        assert!(defaults.signing_keys.is_empty());
        assert_eq!(defaults.admin_token_env, "SIXM_SERVICES_ADMIN_TOKEN");
        assert_eq!(defaults.admin_token_env, DEFAULT_ADMIN_TOKEN_ENV);
        assert_eq!(ADMIN_TOKEN_BYTES, 32);
        assert_eq!(ED25519_KEY_BYTES, 32);
        assert_eq!(defaults.mail_provider_endpoint, None);
        assert_eq!(DEFAULT_MAIL_PROVIDER_ENDPOINT, None);
        assert_eq!(defaults.request_timeout_ms, 5_000);
        assert_eq!(DEFAULT_REQUEST_TIMEOUT_MS, 5_000);
        assert_eq!(defaults.max_auth_body_bytes, 1024);
        assert_eq!(DEFAULT_MAX_AUTH_BODY_BYTES, 1024);
        assert_eq!(defaults.max_heartbeat_body_bytes, 512);
        assert_eq!(DEFAULT_MAX_HEARTBEAT_BODY_BYTES, 512);
        assert_eq!(defaults.argon2_memory_kib, 65_536);
        assert_eq!(DEFAULT_ARGON2_MEMORY_KIB, 65_536);
        assert_eq!(defaults.argon2_iterations, 3);
        assert_eq!(DEFAULT_ARGON2_ITERATIONS, 3);
        assert_eq!(defaults.argon2_parallelism, 1);
        assert_eq!(DEFAULT_ARGON2_PARALLELISM, 1);

        // An empty [services] table resolves to the same defaults.
        assert_eq!(
            Config::from_toml_str("[services]\n", path).unwrap(),
            defaults
        );
    }

    /// The config of the Linux package is where an operator finds every setting.
    #[test]
    fn the_config_of_the_package_names_every_setting() {
        let template = include_str!("../../../../ops/services/config.toml")
            .replace("@SIGNING_KEY@", &"11".repeat(ED25519_KEY_BYTES));
        let set = template
            .lines()
            .map(|line| match line.strip_prefix("# ") {
                Some(rest) if rest.starts_with('[') || is_assignment(rest) => rest,
                _ => line,
            })
            .collect::<Vec<_>>()
            .join("\n");
        Config::from_toml_str(&set, Path::new("config.toml")).expect("every line of it is read");
        for line in format!("{:#?}", Config::default()).lines() {
            let field = line.strip_prefix("    ").and_then(|it| it.split_once(": "));
            if let Some((name, _)) = field
                && name != "signing_keys"
            {
                assert!(
                    set.contains(&format!("\n{name} = ")),
                    "{name} is not in the config"
                );
            }
        }
    }

    fn is_assignment(line: &str) -> bool {
        line.split_once(" = ").is_some_and(|(key, _)| {
            key.bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        })
    }

    #[test]
    fn with_a_domain_the_services_speak_tls() {
        let path = Path::new("test.toml");
        assert_eq!(Config::default().tls(), None);
        let text = "[services]\ndomain = \"services.example.net\"\ntls_dir = \"/srv/tls\"\n";
        let tls = Config::from_toml_str(text, path).unwrap().tls().unwrap();
        assert_eq!(tls.domain, "services.example.net");
        assert!(tls.directory.contains("letsencrypt.org"));
        assert_eq!(tls.folder, Path::new("/srv/tls"));
        for wrong in [
            "domain = \"\"",
            "domain = \"../etc\"",
            "domain = \"a/b\"",
            "acme_directory = \"http://acme.test/dir\"",
        ] {
            let text = format!("[services]\n{wrong}\n");
            assert!(Config::from_toml_str(&text, path).is_err(), "{wrong}");
        }
    }

    #[test]
    fn unknown_key_is_an_error() {
        let error = Config::from_toml_str("[services]\nnot_a_key = true\n", Path::new("test.toml"))
            .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("unknown field"), "{message}");
        assert!(message.contains("not_a_key"), "{message}");

        // Unknown keys outside [services] belong to the shared config and are ignored.
        let config = Config::from_toml_str(
            "schema = 1\n[log]\nfilter = \"info\"\n[services]\npool_size = 3\n",
            Path::new("shared.toml"),
        )
        .unwrap();
        assert_eq!(config.pool_size, 3);
    }

    #[test]
    fn file_values_and_signing_keys_parse() {
        let secret = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
        let text = format!(
            "schema = 1\n[services]\n\
             bind = \"0.0.0.0:9443\"\n\
             database_url = \"postgres://svc:pw@db.internal/sixm\"\n\
             pool_size = 7\n\
             admin_token_env = \"MY_ADMIN_TOKEN\"\n\
             mail_provider_endpoint = \"https://mail.example.test/send\"\n\
             mail_from = \"SixM <no-reply@example.test>\"\n\
             mail_api_key_env = \"MY_MAIL_KEY\"\n\
             reports_dir = \"/srv/sixm/reports\"\n\
             metrics_bind = \"127.0.0.1:9100\"\n\
             request_timeout_ms = 2500\n\
             max_auth_body_bytes = 2048\n\
             max_heartbeat_body_bytes = 256\n\
             argon2_memory_kib = 8192\n\
             argon2_iterations = 2\n\
             argon2_parallelism = 1\n\
             [[services.signing_keys]]\n\
             kid = 1\n\
             secret = \"{secret}\"\n"
        );
        let config = Config::from_toml_str(&text, Path::new("services.toml")).unwrap();
        assert_eq!(config.bind, "0.0.0.0:9443".parse().unwrap());
        assert_eq!(config.database_url, "postgres://svc:pw@db.internal/sixm");
        assert_eq!(config.pool_size, 7);
        assert_eq!(config.admin_token_env, "MY_ADMIN_TOKEN");
        assert_eq!(
            config.mail_provider_endpoint.as_deref(),
            Some("https://mail.example.test/send")
        );
        assert_eq!(
            config.mail_from.as_deref(),
            Some("SixM <no-reply@example.test>")
        );
        assert_eq!(config.mail_api_key_env, "MY_MAIL_KEY");
        assert_eq!(config.reports_dir, Some("/srv/sixm/reports".into()));
        assert_eq!(config.metrics_bind, "127.0.0.1:9100".parse().ok());
        assert_eq!(config.request_timeout_ms, 2500);
        assert_eq!(config.max_auth_body_bytes, 2048);
        assert_eq!(config.max_heartbeat_body_bytes, 256);
        assert_eq!(config.argon2_memory_kib, 8192);
        assert_eq!(config.argon2_iterations, 2);
        assert_eq!(config.argon2_parallelism, 1);
        assert_eq!(
            config.signing_keys,
            vec![SigningKeyEntry {
                kid: 1,
                secret: Zeroizing::new([
                    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c,
                    0x0d, 0x0e, 0x0f, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19,
                    0x1a, 0x1b, 0x1c, 0x1d, 0x1e, 0x1f,
                ]),
            }]
        );
        // Secrets are redacted from Debug output.
        let debug = format!("{config:?}");
        assert!(!debug.contains(secret), "{debug}");
        assert!(debug.contains("<redacted>"), "{debug}");
    }

    #[test]
    fn a_mail_provider_needs_https_and_a_sender() {
        let parse = |text: &str| {
            let text = format!("[services]\n{text}");
            Config::from_toml_str(&text, Path::new("test.toml"))
        };
        let from = "mail_from = \"no-reply@example.test\"";
        for (text, wrong) in [
            (
                format!("{from}\nmail_provider_endpoint = \"http://mail.example.test/\""),
                "mail_provider_endpoint",
            ),
            (
                "mail_provider_endpoint = \"https://mail.example.test/\"".to_owned(),
                "mail_from",
            ),
        ] {
            match parse(&text) {
                Err(crate::Error::InvalidConfig { field, .. }) => assert_eq!(field, wrong),
                other => panic!("{text} is {other:?}"),
            }
        }
        assert!(parse(from).is_ok());
    }

    #[test]
    fn env_beats_file_and_is_validated() {
        let path = Path::new("test.toml");
        let mut config = Config::from_toml_str(
            "[services]\npool_size = 4\ndatabase_url = \"postgres://file/db\"\n",
            path,
        )
        .unwrap();
        config
            .apply_env_overrides_from(|name| match name {
                "SIXM_SERVICES_BIND" => Some("127.0.0.1:9000".to_owned()),
                "SIXM_SERVICES_DATABASE_URL" => Some("postgres://env/db".to_owned()),
                "SIXM_SERVICES_POOL_SIZE" => Some("12".to_owned()),
                "SIXM_SERVICES_ARGON2_MEMORY_KIB" => Some("4096".to_owned()),
                "SIXM_SERVICES_ARGON2_ITERATIONS" => Some("2".to_owned()),
                "SIXM_SERVICES_ARGON2_PARALLELISM" => Some("1".to_owned()),
                _ => None,
            })
            .unwrap();
        assert_eq!(config.bind, "127.0.0.1:9000".parse().unwrap());
        assert_eq!(config.database_url, "postgres://env/db");
        assert_eq!(config.pool_size, 12);
        assert_eq!(config.argon2_memory_kib, 4096);
        assert_eq!(config.argon2_iterations, 2);

        let mut config = Config::default();
        let error = config
            .apply_env_overrides_from(|name| match name {
                "SIXM_SERVICES_POOL_SIZE" => Some("0".to_owned()),
                _ => None,
            })
            .unwrap_err();
        assert!(error.to_string().contains("pool_size"), "{error}");

        let mut config = Config::default();
        let error = config
            .apply_env_overrides_from(|name| match name {
                "SIXM_SERVICES_DATABASE_URL" => Some("mysql://wrong".to_owned()),
                _ => None,
            })
            .unwrap_err();
        assert!(error.to_string().contains("database_url"), "{error}");

        // Only the services-scoped variable configures the production database;
        // the throwaway test database and generic names are ignored.
        let mut config = Config::default();
        config
            .apply_env_overrides_from(|name| match name {
                "DATABASE_URL" | "SIXM_DATABASE_URL" | "SIXM_TEST_DATABASE_URL" => {
                    Some("postgres://wrong/db".to_owned())
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(config.database_url, DEFAULT_DATABASE_URL);
    }

    #[test]
    fn bad_signing_key_and_duplicate_kid_are_refused() {
        let error = Config::from_toml_str(
            "[services]\n[[services.signing_keys]]\nkid = 1\nsecret = \"abcd\"\n",
            Path::new("test.toml"),
        )
        .unwrap_err();
        assert!(error.to_string().contains("kid 1"), "{error}");

        let secret = "11".repeat(32);
        let text = format!(
            "[services]\n\
             [[services.signing_keys]]\nkid = 1\nsecret = \"{secret}\"\n\
             [[services.signing_keys]]\nkid = 1\nsecret = \"{secret}\"\n"
        );
        let error = Config::from_toml_str(&text, Path::new("test.toml")).unwrap_err();
        assert!(error.to_string().contains("duplicate kid 1"), "{error}");
    }

    #[test]
    fn reserved_kid_zero_is_refused() {
        let secret = "11".repeat(32);
        let text =
            format!("[services]\n[[services.signing_keys]]\nkid = 0\nsecret = \"{secret}\"\n");
        let error = Config::from_toml_str(&text, Path::new("test.toml")).unwrap_err();
        assert!(error.to_string().contains("kid 0 is reserved"), "{error}");
    }

    #[test]
    fn argon2_parameters_beyond_argon2_limits_are_refused() {
        let error = Config {
            argon2_memory_kib: u32::MAX,
            argon2_iterations: 1,
            argon2_parallelism: argon2::Params::MAX_P_COST + 1,
            ..Config::default()
        }
        .validate()
        .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("argon2_parallelism"), "{message}");

        let error = Config {
            argon2_memory_kib: 1024,
            argon2_iterations: 1,
            argon2_parallelism: 1024,
            ..Config::default()
        }
        .validate()
        .unwrap_err();
        assert!(matches!(error, super::Error::InvalidConfig { .. }));
    }

    #[test]
    fn default_path_is_the_shared_config_file() {
        assert_eq!(
            Config::default_path(Role::Services),
            sixm_telemetry::paths::data_dir(Role::Services).join("config.toml")
        );
    }

    #[test]
    fn load_missing_is_not_found() {
        let missing: PathBuf =
            std::env::temp_dir().join(format!("sixm-central-missing-{}.toml", std::process::id()));
        let error = Config::load(&missing).unwrap_err();
        assert!(matches!(error, super::Error::ConfigNotFound { .. }));
    }
}
