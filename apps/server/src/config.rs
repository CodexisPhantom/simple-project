//! `[net]` and `[admission]` sections of the server config.
//!
//! The shared config file keeps one section per owner (M0-002); the server reads
//! `[net]` for the developer-mode player cap and build check and `[admission]`
//! for the admission mode and developer-auth switch. Fields omitted from a
//! section take the documented defaults.

use std::path::Path;

use serde::Deserialize;

use sixm_net::NetConfig;
use sixm_security::admission::{AdmissionMode, DEFAULT_MAX_PLAYERS};

/// `[net]` settings consumed by the admission and handshake gates.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct NetSettings {
    /// Developer-mode player cap; `0` falls back to 8. Licensed mode uses the
    /// license certificate's `max_players` instead.
    pub max_players: u16,
    /// Refuse clients whose game build differs from the server's (networking.md §11).
    pub require_same_build: bool,
}

impl Default for NetSettings {
    fn default() -> Self {
        Self {
            max_players: DEFAULT_MAX_PLAYERS,
            require_same_build: true,
        }
    }
}

impl From<&NetSettings> for NetConfig {
    /// Player capacity belongs to the admission policy; the transport config
    /// only takes the build-compatibility switch from `[net]`.
    fn from(settings: &NetSettings) -> Self {
        Self {
            require_same_build: settings.require_same_build,
            ..Self::default()
        }
    }
}

/// `[admission] mode` setting; `auto` resolves to licensed when a verified
/// certificate is loaded and developer mode otherwise.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AdmissionModeSetting {
    /// Licensed if a certificate is present, developer mode otherwise.
    #[default]
    Auto,
    /// Require a license certificate.
    Licensed,
    /// Developer mode with `dev_name` auth.
    Developer,
    /// Offline/LAN mode with local names.
    Offline,
}

/// `[admission]` settings.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct AdmissionSettings {
    /// Licensed, developer, offline or auto resolution.
    pub mode: AdmissionModeSetting,
    /// Accept developer-mode names (`dev_name`) in developer/offline mode.
    pub dev_auth: bool,
}

impl Default for AdmissionSettings {
    fn default() -> Self {
        Self {
            mode: AdmissionModeSetting::Auto,
            dev_auth: true,
        }
    }
}

/// The server-owned sections of the shared config file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerSections {
    /// `[net]` section.
    pub net: NetSettings,
    /// `[admission]` section.
    pub admission: AdmissionSettings,
}

impl ServerSections {
    /// Loads `[net]` and `[admission]` from `path`.
    ///
    /// An absent section yields its defaults; a missing file is
    /// [`sixm_common::Error::ConfigNotFound`].
    pub fn load(path: impl AsRef<Path>) -> sixm_common::Result<Self> {
        let path = path.as_ref();
        let net = sixm_common::config::load_section(path, "net")?;
        let admission = sixm_common::config::load_section(path, "admission")?;
        Ok(Self { net, admission })
    }
}

/// Resolves the configured admission mode to the effective mode once the
/// license certificate availability is known (M8 supplies the certificate).
pub fn resolve_mode(setting: AdmissionModeSetting, has_certificate: bool) -> AdmissionMode {
    match setting {
        AdmissionModeSetting::Auto if has_certificate => AdmissionMode::Licensed,
        AdmissionModeSetting::Auto => AdmissionMode::Developer,
        AdmissionModeSetting::Licensed => AdmissionMode::Licensed,
        AdmissionModeSetting::Developer => AdmissionMode::Developer,
        AdmissionModeSetting::Offline => AdmissionMode::Offline,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AdmissionModeSetting, AdmissionSettings, NetSettings, ServerSections, resolve_mode,
    };
    use sixm_net::NetConfig;
    use sixm_security::admission::AdmissionMode;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

    fn temp_file(suffix: &str, contents: &str) -> PathBuf {
        let id = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "sixm-server-config-{}-{id}-{suffix}.toml",
            std::process::id()
        ));
        std::fs::write(&path, contents).expect("write temp config");
        path
    }

    #[test]
    fn defaults_match_plan_numbers() {
        let net = NetSettings::default();
        assert_eq!(net.max_players, 8);
        assert!(net.require_same_build);
        assert_eq!(NetConfig::from(&net), NetConfig::default());

        let admission = AdmissionSettings::default();
        assert_eq!(admission.mode, AdmissionModeSetting::Auto);
        assert!(admission.dev_auth);
    }

    #[test]
    fn net_config_ignores_admission_max_players() {
        let net = NetSettings {
            max_players: 12,
            require_same_build: false,
        };
        let config = NetConfig::from(&net);
        assert!(!config.require_same_build);
        assert_eq!(
            config,
            NetConfig {
                require_same_build: false,
                ..NetConfig::default()
            }
        );
    }

    #[test]
    fn sections_parse_and_missing_fields_fall_back() {
        let path = temp_file(
            "parse",
            "[net]\nmax_players = 12\n\n[admission]\nmode = \"developer\"\ndev_auth = false\n",
        );
        let sections = ServerSections::load(&path).expect("load sections");
        std::fs::remove_file(&path).ok();
        assert_eq!(sections.net.max_players, 12);
        assert!(sections.net.require_same_build);
        assert_eq!(sections.admission.mode, AdmissionModeSetting::Developer);
        assert!(!sections.admission.dev_auth);
    }

    #[test]
    fn missing_sections_yield_defaults() {
        let path = temp_file("empty", "schema = 1\n");
        let sections = ServerSections::load(&path).expect("load sections");
        std::fs::remove_file(&path).ok();
        assert_eq!(sections, ServerSections::default());
    }

    #[test]
    fn auto_resolves_licensed_only_with_a_certificate() {
        assert_eq!(
            resolve_mode(AdmissionModeSetting::Auto, true),
            AdmissionMode::Licensed
        );
        assert_eq!(
            resolve_mode(AdmissionModeSetting::Auto, false),
            AdmissionMode::Developer
        );
        assert_eq!(
            resolve_mode(AdmissionModeSetting::Offline, true),
            AdmissionMode::Offline
        );
    }
}
