//! What the operator decides: store roots, size caps and the trust policy path for the resource
//! store, and what `server.toml` says of resources and players ([`server_toml`], [`convar`]).
//!
//! Every limit this crate applies during manifest loading has its documented default in this file
//! (`FileTooLarge`, `PackageTooLarge`, `TooManyFiles` and the manifest cap). The values are initial
//! and deliberately conservative: a resource cannot raise them from `resource.toml`.

pub mod convar;
pub mod server_toml;

use std::path::PathBuf;
use std::time::Duration;

use crate::manifest::MAX_MANIFEST_BYTES;

/// Maximum bytes for a single packaged file (32 MiB, scripting.md §4.6).
pub const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum bytes for one package (64 MiB, scripting.md §4.6).
pub const MAX_PACKAGE_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum files in one package (512, scripting.md §4.6).
pub const MAX_PACKAGE_FILES: usize = 512;

/// Maximum bytes the packages of one server may have together (256 MiB, scripting.md §4.6).
pub const MAX_SERVER_BYTES: u64 = 256 * 1024 * 1024;
/// How large the package cache of a client gets (512 MiB, scripting.md §4.6).
pub const MAX_CACHE_BYTES: u64 = 512 * 1024 * 1024;
/// How long a file may stop coming before its stream is given up (scripting.md §4.6).
pub const TRANSFER_STALL: Duration = Duration::from_secs(30);

/// Where the local resource store, cache and trust policy live, and the caps loading enforces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Root of the server's local resource store (one package directory per child).
    pub store_root: PathBuf,
    /// Root of the client-side content-addressed package cache (`cache/packages/<digest>/`).
    pub cache_root: PathBuf,
    /// Path to the operator trust policy (`trust.toml`, next to `server.toml`).
    pub trust_policy_path: PathBuf,
    /// Where resources of a server keep their values ([`KvpStore`](crate::KvpStore)).
    pub kvp_root: PathBuf,
    /// Folders and archives outside of the store root that are installed too.
    pub more_packages: Vec<PathBuf>,
    /// Maximum `resource.toml` size in bytes.
    pub max_manifest_bytes: usize,
    /// Maximum size of one package file in bytes.
    pub max_file_bytes: u64,
    /// Maximum total size of one package in bytes.
    pub max_package_bytes: u64,
    /// Maximum number of files in one package.
    pub max_package_files: usize,
    /// Whether a package keeps the contents of its files in memory. It can then start again after
    /// somebody changed them, which a developer's server needs.
    pub keep_contents: bool,
    /// Maximum total size of what a client gets of one server.
    pub max_server_bytes: u64,
    /// Size of the client's cache above which the package not used for longest goes.
    pub max_cache_bytes: u64,
    /// How long a file may stop coming, or a client stop reading one.
    pub transfer_stall: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            store_root: PathBuf::from("resources"),
            cache_root: PathBuf::from("cache").join("packages"),
            trust_policy_path: PathBuf::from("trust.toml"),
            kvp_root: PathBuf::from("kvp"),
            more_packages: Vec::new(),
            max_manifest_bytes: MAX_MANIFEST_BYTES,
            max_file_bytes: MAX_FILE_BYTES,
            max_package_bytes: MAX_PACKAGE_BYTES,
            max_package_files: MAX_PACKAGE_FILES,
            keep_contents: false,
            max_server_bytes: MAX_SERVER_BYTES,
            max_cache_bytes: MAX_CACHE_BYTES,
            transfer_stall: TRANSFER_STALL,
        }
    }
}

impl Config {
    /// A config rooted at `root`: resource store is `root/resources`, the client cache is
    /// `root/cache/packages`, the trust policy is `root/trust.toml`, and what resources keep is in
    /// `root/kvp`.
    pub fn for_root(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            store_root: root.join("resources"),
            cache_root: root.join("cache").join("packages"),
            trust_policy_path: root.join("trust.toml"),
            kvp_root: root.join("kvp"),
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Config, MAX_CACHE_BYTES, MAX_FILE_BYTES, MAX_MANIFEST_BYTES, MAX_PACKAGE_BYTES,
        MAX_PACKAGE_FILES, MAX_SERVER_BYTES,
    };

    #[test]
    fn defaults_match_the_documented_caps() {
        let config = Config::default();
        assert_eq!(config.max_manifest_bytes, MAX_MANIFEST_BYTES);
        assert_eq!(config.max_file_bytes, MAX_FILE_BYTES);
        assert_eq!(config.max_package_bytes, MAX_PACKAGE_BYTES);
        assert_eq!(config.max_package_files, MAX_PACKAGE_FILES);
        assert_eq!(MAX_FILE_BYTES, 32 * 1024 * 1024);
        assert_eq!(MAX_PACKAGE_BYTES, 64 * 1024 * 1024);
        assert_eq!(MAX_PACKAGE_FILES, 512);
        assert_eq!(config.max_server_bytes, MAX_SERVER_BYTES);
        assert_eq!(MAX_SERVER_BYTES, 256 * 1024 * 1024);
        assert_eq!(config.max_cache_bytes, MAX_CACHE_BYTES);
        assert_eq!(MAX_CACHE_BYTES, 512 * 1024 * 1024);
        assert_eq!(config.transfer_stall.as_secs(), 30);
    }

    #[test]
    fn root_config_places_store_cache_and_trust_policy() {
        let config = Config::for_root("data");
        assert_eq!(
            config.store_root,
            std::path::Path::new("data").join("resources")
        );
        assert_eq!(
            config.cache_root,
            std::path::Path::new("data").join("cache").join("packages")
        );
        assert_eq!(
            config.trust_policy_path,
            std::path::Path::new("data").join("trust.toml")
        );
    }
}
