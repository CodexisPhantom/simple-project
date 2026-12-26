//! `server.toml`, the one file of the server, read once at boot (ADR-0043).
//!
//! `[server]` is what the operator says of it and who may join, `[net]` the network and the build
//! check, `[services]` the central services, which no server needs, `[[spawn]]` and `[environment]`
//! what everyone starts in, and `[log]` the logging. The tables about resources and players are
//! read by [`sixm_resources::parse_server_toml`]. Whatever is left out has the documented default,
//! and a name nobody knows stops the start.

use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr};
use std::num::{NonZeroU32, NonZeroUsize};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use sixm_net::handshake::ServerSettings;
use sixm_net::{InvalidBuildId, NetConfig};
use sixm_proto::DEFAULT_PORT;
use sixm_resources::{ConfigError, ServerConfig, parse_server_toml};
use sixm_security::Accounts;
use sixm_security::services::{ServicesClient, ServicesError};
use sixm_sync::{CreateConfig, EnvironmentConfig, PlayersConfig, SnapshotConfig};

use crate::spawns::SpawnEntry;

/// The name of the file of a server.
pub const FILE: &str = "server.toml";

/// Where new players appear unless the operator says otherwise: the street by the first landmark of
/// ViceHook (f1c765b7, `menu/landmarks.h`), where its self-tests put their cars because the ground is
/// open there on both layers (`menu/menu.cpp`). A car stood at 4.6 m; the ped starts a little above.
const SPAWN_POSITION: [f32; 3] = [655.6, 369.7, 5.5];

/// `[server]` settings: all of it is for the operator to decide.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OperatorSettings {
    /// At most 64 characters.
    pub name: String,
    /// At most 500 bytes.
    pub description: String,
    /// Free text, at most 16 characters.
    pub region: String,
    /// At most 8, of at most 16 characters.
    pub tags: Vec<String>,
    /// Places on the server: any positive number.
    pub max_players: u16,
    /// Whether players need a SixM account: `required`, `optional` or `off`.
    pub accounts: Accounts,
    /// Whether `GET /info.json` says to anybody what this server is.
    pub public_info: bool,
    /// Where players connect: `host:port`, with an IPv6 address in brackets. Only the master list
    /// needs it, and a server without it is not on that list.
    pub address: Option<String>,
}

impl Default for OperatorSettings {
    fn default() -> Self {
        Self {
            // Not a name with SixM in it alone: a list refuses those (`RESERVED_NAMES` of sixm-central).
            name: "My server".to_owned(),
            description: String::new(),
            region: "other".to_owned(),
            tags: Vec::new(),
            max_players: 32,
            accounts: Accounts::default(),
            public_info: true,
            address: None,
        }
    }
}

/// `[net]` settings consumed by the transport and the handshake.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetSettings {
    /// UDP address the server listens on.
    pub bind: SocketAddr,
    /// New connections one address may open in a minute (networking.md §2.4). Players behind one
    /// router share an address. 0 does not parse.
    pub connections_per_minute_per_ip: NonZeroU32,
    /// Connections of one address that may be in their handshake at the same time.
    pub max_half_open_per_ip: NonZeroUsize,
    /// Threads that carry the connections. The game itself runs on one of its own.
    pub threads: NonZeroUsize,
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
        let limits = NetConfig::default();
        Self {
            bind: SocketAddr::from((Ipv4Addr::UNSPECIFIED, DEFAULT_PORT)),
            connections_per_minute_per_ip: limits.connections_per_minute_per_ip,
            max_half_open_per_ip: NonZeroUsize::MIN.saturating_add(limits.max_half_open_per_ip - 1),
            threads: NonZeroUsize::MIN.saturating_add(1),
            game_build: None,
            snapshot_hz: told.snapshot_hz,
            interp_delay_ms: told.interp_delay_ms,
            n_ped: told.n_ped,
            n_vehicle: told.n_vehicle,
            require_same_build: true,
            budget_bytes_per_s: PlayersConfig::default().budget_bytes_per_s,
            spawn_position: SPAWN_POSITION,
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
    /// The capacity comes from `[server]`; the transport config takes the build-compatibility
    /// switch and the limits of one address from `[net]`.
    fn from(settings: &NetSettings) -> Self {
        Self {
            require_same_build: settings.require_same_build,
            connections_per_minute_per_ip: settings.connections_per_minute_per_ip,
            max_half_open_per_ip: settings.max_half_open_per_ip.get(),
            ..Self::default()
        }
    }
}

/// `[services]` settings: where the central services are. A server without them works all the same.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServicesSettings {
    /// `false` sends nothing to anybody. Tickets are checked all the same.
    pub enabled: bool,
    /// The address of the services, `https://` unless they run on this machine.
    pub base_url: Option<String>,
    /// How long one request may take.
    pub request_timeout_ms: u64,
}

impl Default for ServicesSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            base_url: None,
            request_timeout_ms: 5000,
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
#[serde(default, deny_unknown_fields)]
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

/// The sections of `server.toml` that are the server's own.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ServerSections {
    /// `[server]` section.
    pub server: OperatorSettings,
    /// `[net]` section.
    pub net: NetSettings,
    /// `[services]` section.
    pub services: ServicesSettings,
    /// `[[spawn]]` entries.
    #[serde(rename = "spawn")]
    pub spawns: Vec<SpawnEntry>,
    /// `[environment]` section.
    pub environment: EnvironmentSettings,
    /// `[log]` is read by `sixm-common`, which lets unknown names through: they stop here.
    #[serde(rename = "log", deserialize_with = "log_names")]
    _log: (),
}

fn log_names<'de, D: serde::Deserializer<'de>>(from: D) -> Result<(), D::Error> {
    LogNames::deserialize(from).map(drop)
}

/// What `[log]` may say.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(dead_code, reason = "only the names and types are checked")]
struct LogNames {
    filter: Option<IgnoredString>,
    dir: Option<IgnoredString>,
    file: Option<bool>,
    console: Option<bool>,
    max_file_mb: Option<u32>,
    max_dir_mb: Option<u32>,
    retention_days: Option<u32>,
    queue_lines: Option<usize>,
}

/// A text whose content is for somebody else.
#[derive(Default)]
struct IgnoredString;

impl<'de> Deserialize<'de> for IgnoredString {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        String::deserialize(from)?;
        Ok(Self)
    }
}

/// Reads all the text of a `server.toml` says. The error has the line and the name, and never a
/// value.
fn parse(text: &str) -> Result<(ServerSections, ServerConfig), ConfigError> {
    let resources = parse_server_toml(text)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let sections = toml::from_str(text).map_err(|error| ConfigError::from_toml(text, &error))?;
    Ok((sections, resources))
}

/// Reads the `server.toml` at `path`. A server without one runs with the defaults and without
/// resources.
pub fn load(path: &Path) -> Result<(ServerSections, ServerConfig), String> {
    let failed = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    // Left there, its rights and limits would be gone without a word.
    let old = path.with_file_name("server.cfg");
    if old.exists() {
        return Err(format!(
            "{}: the server does not read this file any more. Write what its lines say into {}, \
             see \"From server.cfg\" in docs/guide/server/settings.md, and take it away",
            old.display(),
            path.display()
        ));
    }
    // An upgrade may put a new file beside the old one, whose settings would be gone without a word.
    refuse_old_settings(path)?;
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Default::default()),
        Err(error) => return Err(failed(&error)),
    };
    let (sections, resources) = parse(&text).map_err(|error| failed(&error))?;
    Ok((sections, resources))
}

/// The settings of a server were in `config.toml`. The launcher and the client have a file of that
/// name too, so it is only refused when it says something of a server.
fn refuse_old_settings(path: &Path) -> Result<(), String> {
    let old = path.with_file_name("config.toml");
    let table = std::fs::read_to_string(&old).ok();
    let table: Option<toml::Table> = table.and_then(|text| toml::from_str(&text).ok());
    let of_a_server = table.is_some_and(|it| it.contains_key("server") || it.contains_key("net"));
    if path == old || !of_a_server {
        return Ok(());
    }
    Err(format!(
        "{}: the server reads {} now. Move what it says there and take this file away",
        old.display(),
        path.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::{
        EnvironmentSettings, NetSettings, OperatorSettings, ServerSections, ServicesError,
        ServicesSettings, load, parse,
    };
    use sixm_net::handshake::ServerSettings;
    use sixm_net::{BuildId, NetConfig};
    use sixm_security::Accounts;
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

    /// The page of the settings has every one of them, and its defaults are the ones used.
    #[test]
    fn the_settings_page_has_every_setting_with_its_default() {
        // Git gives the lines another end on Windows.
        let page = include_str!("../../../docs/guide/server/settings.md").replace("\r\n", "\n");
        let (_, block) = page
            .split_once("```toml title=\"config.toml\"\n")
            .expect("the block of defaults");
        let (block, _) = block.split_once("```").expect("its end");
        let file = temp_file("page", block);
        let read = load(&file)
            .map(|(sections, _)| sections)
            .expect("the block loads");
        let common = sixm_common::Config::load(&file).expect("the block loads");
        std::fs::remove_file(&file).ok();
        assert_eq!(read, ServerSections::default());
        assert_eq!(common, sixm_common::Config::default().with_env_overrides());

        let file = temp_file(
            "spawn",
            "[[spawn]]\nkind = 'ped'\nmodel = 'a'\nposition = [0, 0, 0]\n",
        );
        let spawns = load(&file)
            .map(|(sections, _)| sections)
            .expect("an entry")
            .spawns;
        std::fs::remove_file(&file).ok();
        let spawn = spawns.first().expect("an entry");
        let every = (&read.server, &read.net, &read.services, &read.environment);
        let every = format!("{every:#?}\n{:#?}\n{spawn:#?}", common.log);
        for line in every.lines() {
            if let Some((name, _)) = line.trim().split_once(": ") {
                let row = format!("| `{name}` |");
                assert!(page.contains(&row), "{name} is not on the page");
            }
        }
    }

    /// What the page tells an owner to copy is read by the server.
    #[test]
    fn the_server_reads_every_block_of_the_page_of_common_changes() {
        let page =
            include_str!("../../../docs/guide/server/common-changes.md").replace("\r\n", "\n");
        let blocks = page.split("```").skip(1).step_by(2);
        let mut count = 0;
        for block in blocks {
            let (info, text) = block.split_once('\n').expect("a block");
            if info.starts_with("toml") {
                let file = temp_file("common", text);
                ServerSections::load(&file).expect(text);
                sixm_common::Config::load(&file).expect(text);
                std::fs::remove_file(&file).ok();
            } else {
                assert!(info.starts_with("cfg"), "nothing checks a block of {info}");
                sixm_resources::parse_server_cfg(text).expect(text);
            }
            count += 1;
        }
        assert!(count > 10, "{count}");
    }

    #[test]
    fn defaults_match_plan_numbers() {
        let net = NetSettings::default();
        assert!(net.require_same_build);
        assert_eq!(NetConfig::from(&net), NetConfig::default());

        let server = OperatorSettings::default();
        assert_eq!(
            (server.max_players, server.accounts),
            (32, Accounts::Optional)
        );
        assert!(server.public_info);
    }

    #[test]
    fn the_limits_of_one_address_are_settings() {
        let text =
            "[net]\nconnections_per_minute_per_ip = 500\nmax_half_open_per_ip = 64\nthreads = 4\n";
        let path = temp_file("limits", text);
        let net = load(&path)
            .map(|(sections, _)| sections)
            .expect("load sections")
            .net;
        let config = NetConfig::from(&net);
        assert_eq!(config.connections_per_minute_per_ip.get(), 500);
        assert_eq!(config.max_half_open_per_ip, 64);
        assert_eq!(net.threads.get(), 4);

        for key in [
            "connections_per_minute_per_ip",
            "max_half_open_per_ip",
            "threads",
        ] {
            std::fs::write(&path, format!("[net]\n{key} = 0\n")).expect("written");
            let refused = load(&path)
                .map(|(sections, _)| sections)
                .expect_err("0 lets nobody in");
            let said = refused.to_string();
            assert!(said.contains("line 2") && said.contains(key), "{said}");
        }
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn the_operator_decides_who_may_join() {
        let text = "[server]\nname = \"Nights\"\ndescription = \"Slow cars.\"\ntags = [\"rp\"]\n\
                    max_players = 128\naccounts = \"required\"\npublic_info = false\n\n\
                    [net]\nrequire_same_build = false\n";
        let path = temp_file("parse", text);
        let sections = load(&path)
            .map(|(sections, _)| sections)
            .expect("load sections");
        assert!(!NetConfig::from(&sections.net).require_same_build);
        let expected = OperatorSettings {
            name: "Nights".to_owned(),
            description: "Slow cars.".to_owned(),
            tags: vec!["rp".to_owned()],
            max_players: 128,
            accounts: Accounts::Required,
            public_info: false,
            ..OperatorSettings::default()
        };
        assert_eq!(sections.server, expected);

        // A slip would leave the door open.
        std::fs::write(&path, "[server]\nacounts = \"required\"\n").expect("written");
        assert!(load(&path).map(|(sections, _)| sections).is_err());
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn the_services_are_only_used_when_they_are_named_and_allowed() {
        let load = |text: &str| {
            let path = temp_file("services", text);
            let sections = load(&path)
                .map(|(sections, _)| sections)
                .expect("load sections");
            std::fs::remove_file(&path).ok();
            sections
        };
        let defaults = load("");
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
        let net = load(&path)
            .map(|(sections, _)| sections)
            .expect("load sections")
            .net;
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
        let settings = load(&path)
            .map(|(sections, _)| sections)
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
    fn the_example_of_the_linux_package_says_the_defaults() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ops/linux/server.toml");
        let (sections, resources) = load(path.as_ref()).expect("the example");
        assert_eq!(sections, ServerSections::default());
        assert!(resources.resources.is_empty() && resources.convars.is_empty());
    }

    #[test]
    fn a_name_nobody_knows_stops_the_start_in_every_table() {
        for table in [
            "server",
            "net",
            "services",
            "environment",
            "log",
            "resources",
            "[spawn]",
        ] {
            let text = format!("[{table}]\ntypo = \"hunter2\"\n");
            let said = parse(&text).expect_err(table).to_string();
            assert!(said.starts_with("line 2: typo: unknown field"), "{said}");
            assert!(!said.contains("hunter2"), "{said}");
        }
        let said = parse("[ui]\n").expect_err("of the launcher").to_string();
        assert!(said.contains("unknown field `ui`"), "{said}");
        let said = parse("[log]\nfile = \"hunter2\"\n").expect_err("a text");
        assert!(!said.to_string().contains("hunter2"), "{said}");
    }

    #[test]
    fn the_files_of_before_stop_the_start() {
        let folder = std::env::temp_dir().join(format!("sixm-old-files-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder");
        let path = folder.join("server.toml");
        load(&path).expect("nothing is there");

        // That of the launcher.
        std::fs::write(folder.join("config.toml"), "[ui]\n").expect("written");
        load(&path).expect("it says nothing of a server");
        std::fs::write(folder.join("config.toml"), "[net]\n").expect("written");
        let said = load(&path).expect_err("the settings are there");
        assert!(said.contains("take this file away"), "{said}");
        // Nor beside a new file, which a package may have put there.
        std::fs::write(&path, "").expect("written");
        load(&path).expect_err("the settings are still there");

        std::fs::remove_file(folder.join("config.toml")).expect("taken away");
        load(&path).expect("moved");
        std::fs::write(folder.join("server.cfg"), "ensure chat\n").expect("written");
        let said = load(&path).expect_err("it is not read");
        assert!(
            said.contains("server.cfg") && said.contains("From server.cfg"),
            "{said}"
        );
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn missing_sections_yield_defaults() {
        let path = temp_file("empty", "schema = 1\n");
        let sections = load(&path)
            .map(|(sections, _)| sections)
            .expect("load sections");
        std::fs::remove_file(&path).ok();
        assert_eq!(sections, ServerSections::default());
    }
}
