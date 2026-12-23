//! The sections of the config that belong to the server.
//!
//! The shared config file keeps one section per owner (M0-002); the server reads
//! `[net]` for the developer-mode player cap and build check, `[admission]`
//! for the admission mode and developer-auth switch, `[license]` and
//! `[services]` for a licensed server, the `[[spawn]]` entries and the
//! `[environment]` everyone starts in. Fields omitted from a
//! section take the documented defaults.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use sixm_net::handshake::ServerSettings;
use sixm_net::{InvalidBuildId, NetConfig};
use sixm_proto::DEFAULT_PORT;
use sixm_security::admission::{AdmissionMode, DEFAULT_MAX_PLAYERS};
use sixm_security::services::{ServicesClient, ServicesError};
use sixm_sync::{CreateConfig, EnvironmentConfig, PlayersConfig, SnapshotConfig};

use crate::spawns::SpawnEntry;

/// `[net]` settings consumed by the admission and handshake gates.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct NetSettings {
    /// UDP address the server listens on.
    pub bind: SocketAddr,
    /// Developer-mode player cap; `0` falls back to 8. Licensed mode uses the
    /// license certificate's `max_players` instead.
    pub max_players: u16,
    /// Refuse clients whose game build differs from the server's (networking.md §11).
    pub require_same_build: bool,
    /// The server's game build, as the name of its build data file without `.toml`.
    pub game_build: Option<String>,
    /// Snapshots per second sent to each client.
    pub snapshot_hz: u16,
    /// Interpolation delay clients apply, in milliseconds.
    pub interp_delay_ms: u16,
    /// Remote peds in a client's interest set.
    pub n_ped: u16,
    /// Remote vehicles in a client's interest set.
    pub n_vehicle: u16,
    /// Bytes per second of positions sent to one client; above it, it is told less about what is
    /// far away (networking.md §10).
    pub budget_bytes_per_s: u32,
    /// Where new players appear, in metres.
    pub spawn_position: [f32; 3],
    /// Build data file whose `[models]` may be created. Relative to the folder of the config.
    pub build_data: Option<PathBuf>,
    /// The only models that may be created, by name; unset allows all of the build data.
    pub allowed_models: Option<Vec<String>>,
    /// Let clients ask for entities (networking.md §7.6).
    pub allow_client_create: bool,
    /// Vehicles in one routing bucket.
    pub max_vehicles_per_bucket: usize,
    /// Peds in one routing bucket, without those of players.
    pub max_server_peds_per_bucket: usize,
}

impl Default for NetSettings {
    fn default() -> Self {
        let told = ServerSettings::default();
        let create = CreateConfig::default();
        Self {
            bind: SocketAddr::from((Ipv4Addr::UNSPECIFIED, DEFAULT_PORT)),
            game_build: None,
            snapshot_hz: told.snapshot_hz,
            interp_delay_ms: told.interp_delay_ms,
            n_ped: told.n_ped,
            n_vehicle: told.n_vehicle,
            max_players: DEFAULT_MAX_PLAYERS,
            require_same_build: true,
            budget_bytes_per_s: PlayersConfig::default().budget_bytes_per_s,
            spawn_position: PlayersConfig::default().spawn_position,
            build_data: None,
            allowed_models: None,
            allow_client_create: create.allow_client_create,
            max_vehicles_per_bucket: create.vehicles_per_bucket,
            max_server_peds_per_bucket: create.peds_per_bucket,
        }
    }
}

impl NetSettings {
    /// Which entities may be created.
    pub fn create_config(&self) -> CreateConfig {
        CreateConfig {
            vehicles_per_bucket: self.max_vehicles_per_bucket,
            peds_per_bucket: self.max_server_peds_per_bucket,
            allow_client_create: self.allow_client_create,
            ..CreateConfig::default()
        }
    }

    /// How players are simulated. `ped_model` is the model id of their peds.
    pub fn players_config(&self, ped_model: u64) -> PlayersConfig {
        PlayersConfig {
            snapshot_hz: self.snapshot_hz,
            snapshot: SnapshotConfig {
                n_ped: usize::from(self.n_ped),
                n_vehicle: usize::from(self.n_vehicle),
                ..SnapshotConfig::default()
            },
            budget_bytes_per_s: self.budget_bytes_per_s,
            spawn_position: self.spawn_position,
            ped_model,
            ..PlayersConfig::default()
        }
    }

    /// What the handshake tells every client. The tick rate is not a setting (D15).
    pub fn server_settings(&self) -> Result<ServerSettings, InvalidBuildId> {
        let build = self.game_build.as_deref().map(str::parse).transpose()?;
        Ok(ServerSettings {
            build,
            snapshot_hz: self.snapshot_hz,
            interp_delay_ms: self.interp_delay_ms,
            n_ped: self.n_ped,
            n_vehicle: self.n_vehicle,
            ..ServerSettings::default()
        })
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

/// `[license]` settings.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct LicenseSettings {
    /// The license file. Relative to the folder of the config.
    pub path: PathBuf,
}

impl Default for LicenseSettings {
    fn default() -> Self {
        Self {
            path: PathBuf::from("sixm-license.toml"),
        }
    }
}

/// `[services]` settings: where the central services are, and the row of the server in the browser.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ServicesSettings {
    /// `false` sends nothing to anybody. Tickets are checked all the same.
    pub enabled: bool,
    /// The address of the services, `https://` unless they run on this machine.
    pub base_url: Option<String>,
    /// How long one request may take.
    pub request_timeout_ms: u64,
    /// The name in the browser.
    pub name: Option<String>,
    /// Where players connect: `host:port`, with an IPv6 address in brackets.
    pub address: Option<String>,
    /// Free text, at most 16 characters.
    pub region: String,
    /// At most 8, of at most 16 characters.
    pub tags: Vec<String>,
}

impl Default for ServicesSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            base_url: None,
            request_timeout_ms: 5000,
            name: None,
            address: None,
            region: "other".to_owned(),
            tags: Vec::new(),
        }
    }
}

impl ServicesSettings {
    /// The services, if the server may talk to them and knows where they are.
    pub fn client(&self) -> Result<Option<ServicesClient>, ServicesError> {
        let base_url = self.base_url.as_ref().filter(|_| self.enabled);
        let timeout = Duration::from_millis(self.request_timeout_ms);
        base_url
            .map(|base_url| ServicesClient::new(base_url, timeout))
            .transpose()
    }
}

/// `[environment]` settings: the clock and the weather at startup.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(default)]
pub struct EnvironmentSettings {
    /// Minutes since midnight, 0 to 1439.
    pub minute_of_day: u16,
    /// Index into the `[weather]` table of the build data.
    pub weather: u16,
    /// Minutes of the game per real second; 0 stops the clock.
    pub clock_rate: f32,
}

impl Default for EnvironmentSettings {
    fn default() -> Self {
        let config = EnvironmentConfig::default();
        Self {
            minute_of_day: config.minute_of_day,
            weather: config.weather,
            clock_rate: config.clock_rate,
        }
    }
}

impl EnvironmentSettings {
    /// The settings for the simulation, or what is wrong with them.
    pub fn config(&self) -> Result<EnvironmentConfig, &'static str> {
        if self.minute_of_day >= 24 * 60 {
            return Err("minute_of_day is not below 1440");
        }
        if !self.clock_rate.is_finite() || self.clock_rate < 0.0 {
            return Err("clock_rate is not a positive number");
        }
        Ok(EnvironmentConfig {
            minute_of_day: self.minute_of_day,
            weather: self.weather,
            clock_rate: self.clock_rate,
            ..EnvironmentConfig::default()
        })
    }
}

/// The server-owned sections of the shared config file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServerSections {
    /// `[net]` section.
    pub net: NetSettings,
    /// `[admission]` section.
    pub admission: AdmissionSettings,
    /// `[license]` section.
    pub license: LicenseSettings,
    /// `[services]` section.
    pub services: ServicesSettings,
    /// `[[spawn]]` entries.
    pub spawns: Vec<SpawnEntry>,
    /// `[environment]` section.
    pub environment: EnvironmentSettings,
}

impl ServerSections {
    /// Loads every section of the server from `path`.
    ///
    /// An absent section yields its defaults; a missing file is
    /// [`sixm_common::Error::ConfigNotFound`].
    pub fn load(path: impl AsRef<Path>) -> sixm_common::Result<Self> {
        let path = path.as_ref();
        let net = sixm_common::config::load_section(path, "net")?;
        let admission = sixm_common::config::load_section(path, "admission")?;
        let license = sixm_common::config::load_section(path, "license")?;
        let services = sixm_common::config::load_section(path, "services")?;
        let spawns = sixm_common::config::load_section(path, "spawn")?;
        let environment = sixm_common::config::load_section(path, "environment")?;
        Ok(Self {
            net,
            admission,
            license,
            services,
            spawns,
            environment,
        })
    }
}

/// Resolves the configured admission mode to the effective mode. Only a
/// certificate that was verified counts: with an expired one `auto` is
/// developer mode, as without any.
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
        AdmissionModeSetting, AdmissionSettings, EnvironmentSettings, NetSettings, ServerSections,
        ServicesError, ServicesSettings, resolve_mode,
    };
    use sixm_net::handshake::ServerSettings;
    use sixm_net::{BuildId, NetConfig};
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
            ..NetSettings::default()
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
    fn the_services_are_only_used_when_they_are_named_and_allowed() {
        let load = |text: &str| {
            let path = temp_file("services", text);
            let sections = ServerSections::load(&path).expect("load sections");
            std::fs::remove_file(&path).ok();
            sections
        };
        let defaults = load("");
        assert_eq!(defaults.license.path, PathBuf::from("sixm-license.toml"));
        assert!(defaults.services.enabled);
        assert_eq!(defaults.services.request_timeout_ms, 5000);
        assert!(defaults.services.client().expect("no address").is_none());

        let named = "[services]\nbase_url = \"https://services.example.test\"\n";
        let named = load(named).services;
        assert!(named.client().expect("a good address").is_some());
        let off = ServicesSettings {
            enabled: false,
            ..named.clone()
        };
        assert!(off.client().expect("not looked at").is_none());
        let open = ServicesSettings {
            base_url: Some("http://services.example.test".to_owned()),
            ..named
        };
        assert_eq!(open.client().err(), Some(ServicesError::Address));
    }

    #[test]
    fn handshake_settings_come_from_the_net_section() {
        let path = temp_file(
            "handshake",
            "[net]\nbind = \"127.0.0.1:0\"\nsnapshot_hz = 10\nn_ped = 32\n\
             game_build = \"1794606036-7e4cf638cd8febe3\"\n",
        );
        let net = ServerSections::load(&path).expect("load sections").net;
        std::fs::remove_file(&path).ok();
        assert_eq!(net.bind.to_string(), "127.0.0.1:0");
        let told = net.server_settings().expect("valid build id");
        assert_eq!(
            told,
            ServerSettings {
                build: Some(BuildId {
                    timestamp: 1_794_606_036,
                    hash: 0x7e4c_f638_cd8f_ebe3,
                }),
                snapshot_hz: 10,
                n_ped: 32,
                ..ServerSettings::default()
            }
        );

        let wrong = NetSettings {
            game_build: Some("1.0.2.1".to_owned()),
            ..NetSettings::default()
        };
        assert!(wrong.server_settings().is_err());
    }

    #[test]
    fn the_environment_section_is_checked() {
        let text = "[environment]\nminute_of_day = 1439\nweather = 3\nclock_rate = 0.0\n";
        let path = temp_file("environment", text);
        let settings = ServerSections::load(&path)
            .expect("load sections")
            .environment;
        std::fs::remove_file(&path).ok();
        let config = settings.config().expect("valid");
        assert_eq!((config.minute_of_day, config.weather), (1_439, 3));

        for wrong in [
            EnvironmentSettings {
                minute_of_day: 1_440,
                ..settings
            },
            EnvironmentSettings {
                clock_rate: f32::NAN,
                ..settings
            },
            EnvironmentSettings {
                clock_rate: -1.0,
                ..settings
            },
        ] {
            assert!(wrong.config().is_err(), "{wrong:?}");
        }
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
