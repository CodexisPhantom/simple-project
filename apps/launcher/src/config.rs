//! The settings of the launcher in `config.toml`, and how they are written back.
//!
//! The client and the user have settings in the same file, comments included. So a save changes the
//! keys of the launcher, and of those only the ones with another value (launcher.md, "Data").

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fs, io};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use sixm_layers::manifest::Accepted;
use sixm_layers::{Channel, ConnectTarget, LayerId, LayerRecord};
use sixm_security::key::PUBLIC_KEY_LEN;
use sixm_security::services::{ServicesClient, ServicesError};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value};

/// Servers in the list of the ones the user has been on.
const RECENT: usize = 12;
/// How long the services may take for one answer.
const PATIENCE: Duration = Duration::from_secs(10);

/// What the launcher keeps from one run to the next.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub channel: Channel,
    pub game: Game,
    pub layer: Option<Layer>,
    pub install: Install,
    pub cef: Cef,
    pub connect: Connect,
    pub favorites: Favorites,
    pub updates: Updates,
    pub report: Report,
    pub services: Services,
    pub client: Client,
}

/// What the client reads when the game starts.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Client {
    /// The name as a guest, as typed. Empty means "Player".
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Game {
    /// The program that the layer starts.
    pub exe: PathBuf,
}

/// The layer in use, as detection found it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Layer {
    pub id: LayerId,
    #[serde(default)]
    pub chosen: bool,
    pub root: PathBuf,
    pub exe: PathBuf,
    #[serde(default)]
    pub fingerprint: String,
}

/// What the launcher put into the mods folder.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Install {
    pub mods_folder: PathBuf,
    /// The folder of SixM in the Proton prefix of the layer; empty where the launcher's own is it.
    pub data_folder: PathBuf,
    pub client_version: String,
    pub client_sha256: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Cef {
    pub installed: bool,
    pub version: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Connect {
    pub last: String,
    /// The newest first.
    pub recent: Vec<String>,
    /// The public keys of the servers that came from the list of the services, in base64url: without
    /// them there is no ticket for a visit from Home.
    pub keys: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Favorites {
    pub servers: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct Updates {
    pub auto_check_on_start: bool,
    pub last_check: String,
    /// The newest manifest that was accepted, for each channel: an older one is refused
    /// (launcher.md §7.1).
    pub last_sequence_stable: u64,
    pub last_sequence_beta: u64,
    /// Their digests: two manifests may not have the same number.
    pub manifest_sha256_stable: String,
    pub manifest_sha256_beta: String,
}

impl Default for Updates {
    fn default() -> Self {
        Self {
            auto_check_on_start: true,
            last_check: String::new(),
            last_sequence_stable: 0,
            last_sequence_beta: 0,
            manifest_sha256_stable: String::new(),
            manifest_sha256_beta: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct Report {
    pub include_dumps: bool,
    pub include_layer_log: bool,
}

impl Default for Report {
    fn default() -> Self {
        Self {
            include_dumps: true,
            include_layer_log: true,
        }
    }
}

/// The launcher reads this section and never writes it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Services {
    /// Other services than the ones this launcher was built for.
    pub base_url: String,
}

impl Services {
    /// The services, if there are any to ask. A build of a developer has none.
    pub fn client(&self) -> Option<Result<ServicesClient, ServicesError>> {
        let address = match &*self.base_url {
            "" => option_env!("SIXM_SERVICES_URL")?,
            address => address,
        };
        Some(ServicesClient::new(address, PATIENCE))
    }
}

impl Updates {
    /// The newest manifest of `channel` that was accepted.
    pub fn last(&self, channel: Channel) -> Option<Accepted> {
        let (sequence, digest) = match channel {
            Channel::Stable => (self.last_sequence_stable, &self.manifest_sha256_stable),
            Channel::Beta => (self.last_sequence_beta, &self.manifest_sha256_beta),
        };
        let sha256 = digest.clone().try_into().ok()?;
        Some(Accepted { sequence, sha256 })
    }

    /// Remembers that one was accepted.
    pub fn accept(&mut self, channel: Channel, accepted: Accepted, now: String) {
        let digest = accepted.sha256.to_string();
        match channel {
            Channel::Stable => {
                self.last_sequence_stable = accepted.sequence;
                self.manifest_sha256_stable = digest;
            }
            Channel::Beta => {
                self.last_sequence_beta = accepted.sequence;
                self.manifest_sha256_beta = digest;
            }
        }
        self.last_check = now;
    }
}

impl Settings {
    /// Remembers that the user went to a server.
    pub fn visit(&mut self, target: &ConnectTarget) {
        let address = target.to_string();
        self.connect.recent.retain(|it| *it != address);
        self.connect.recent.insert(0, address.clone());
        self.connect.recent.truncate(RECENT);
        self.connect.last = address;
        let (recent, favorites) = (&self.connect.recent, &self.favorites.servers);
        let is_known = |it: &String| recent.contains(it) || favorites.contains(it);
        self.connect.keys.retain(|address, _| is_known(address));
    }

    /// Remembers which key the list has for a server.
    pub fn learn(&mut self, target: &ConnectTarget, key: &[u8; PUBLIC_KEY_LEN]) {
        let key = URL_SAFE_NO_PAD.encode(key);
        self.connect.keys.insert(target.to_string(), key);
    }

    /// The key of a server that came from the list.
    pub fn key_of(&self, target: &ConnectTarget) -> Option<[u8; PUBLIC_KEY_LEN]> {
        let key = self.connect.keys.get(&target.to_string())?;
        URL_SAFE_NO_PAD.decode(key).ok()?.try_into().ok()
    }

    /// Marks a server as a favourite, or takes the mark away. The user may have written it into the
    /// file in another way, without the port for example.
    pub fn star(&mut self, target: &ConnectTarget) {
        let servers = &mut self.favorites.servers;
        let before = servers.len();
        servers.retain(|it| it.parse().as_ref() != Ok(target));
        if servers.len() == before {
            servers.push(target.to_string());
        }
    }

    /// Whether a server has the mark.
    pub fn is_favorite(&self, target: &ConnectTarget) -> bool {
        let mut servers = self.favorites.servers.iter();
        servers.any(|it| it.parse().as_ref() == Ok(target))
    }

    /// The layer as detection wants it back.
    pub fn layer_record(&self) -> Option<LayerRecord> {
        let layer = self.layer.clone()?;
        let mods_folder = &self.install.mods_folder;
        Some(LayerRecord {
            id: layer.id,
            chosen: layer.chosen,
            root: layer.root,
            exe: layer.exe,
            fingerprint: layer.fingerprint,
            mods_folder: (!mods_folder.as_os_str().is_empty()).then(|| mods_folder.clone()),
        })
    }

    fn write_into(&self, document: &mut DocumentMut) {
        let is_beta = self.channel == Channel::Beta;
        put(
            document,
            &["channel"],
            if is_beta { "beta" } else { "stable" },
        );
        put(document, &["game", "exe"], text(&self.game.exe));
        match &self.layer {
            Some(layer) => {
                put(document, &["layer", "id"], layer.id.as_str());
                put(document, &["layer", "chosen"], layer.chosen);
                put(document, &["layer", "root"], text(&layer.root));
                put(document, &["layer", "exe"], text(&layer.exe));
                put(document, &["layer", "fingerprint"], &*layer.fingerprint);
            }
            None => drop(document.remove("layer")),
        }
        let install = &self.install;
        put(
            document,
            &["install", "mods_folder"],
            text(&install.mods_folder),
        );
        put(
            document,
            &["install", "data_folder"],
            text(&install.data_folder),
        );
        put(
            document,
            &["install", "client_version"],
            &*install.client_version,
        );
        put(
            document,
            &["install", "client_sha256"],
            &*install.client_sha256,
        );
        put(document, &["cef", "installed"], self.cef.installed);
        put(document, &["cef", "version"], &*self.cef.version);
        put(document, &["connect", "last"], &*self.connect.last);
        put(document, &["connect", "recent"], list(&self.connect.recent));
        let keys: InlineTable = self.connect.keys.iter().collect();
        put(document, &["connect", "keys"], keys);
        put(
            document,
            &["favorites", "servers"],
            list(&self.favorites.servers),
        );
        let updates = &self.updates;
        let sequence = |number: u64| i64::try_from(number).unwrap_or(i64::MAX);
        put(
            document,
            &["updates", "auto_check_on_start"],
            updates.auto_check_on_start,
        );
        put(document, &["updates", "last_check"], &*updates.last_check);
        put(
            document,
            &["updates", "last_sequence_stable"],
            sequence(updates.last_sequence_stable),
        );
        put(
            document,
            &["updates", "last_sequence_beta"],
            sequence(updates.last_sequence_beta),
        );
        let digests = [
            ("manifest_sha256_stable", &updates.manifest_sha256_stable),
            ("manifest_sha256_beta", &updates.manifest_sha256_beta),
        ];
        for (key, digest) in digests {
            put(document, &["updates", key], &**digest);
        }
        put(
            document,
            &["report", "include_dumps"],
            self.report.include_dumps,
        );
        put(
            document,
            &["report", "include_layer_log"],
            self.report.include_layer_log,
        );
        // No section for a name that was never chosen.
        let is_there = document
            .get("client")
            .is_some_and(|it| it.get("name").is_some());
        if is_there || !self.client.name.is_empty() {
            put(document, &["client", "name"], &*self.client.name);
        }
    }
}

/// Paths of Windows are Unicode for everybody who does not work hard on it.
fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn list(items: &[String]) -> Array {
    items.iter().map(String::as_str).collect()
}

/// Sets one key. A value that is the same stays as the user wrote it, and an empty one is not added.
fn put(document: &mut DocumentMut, path: &[&str], value: impl Into<Value>) {
    let value = value.into();
    let (key, tables) = path.split_last().expect("a key");
    let mut table: &mut Table = document.as_table_mut();
    for name in tables {
        let item = table.entry(name).or_insert_with(toml_edit::table);
        if item.as_table_mut().is_none() {
            // `layer = 3` or an inline table: not what this launcher writes, and in its way.
            *item = toml_edit::table();
        }
        table = item.as_table_mut().expect("just made");
    }
    match table.get_mut(key) {
        Some(Item::Value(old)) => {
            if plain(old) != plain(&value) {
                let decor = old.decor().clone();
                *old = value;
                *old.decor_mut() = decor;
            }
        }
        Some(item) => *item = Item::Value(value),
        None => drop(table.insert(key, Item::Value(value))),
    }
}

/// A value without the way it is written.
fn plain(value: &Value) -> String {
    let mut value = value.clone();
    value.decor_mut().clear();
    match &value {
        Value::String(it) => format!("{:?}", it.value()),
        Value::Array(it) => it.iter().map(plain).collect::<Vec<_>>().join("\n"),
        Value::Integer(it) => it.value().to_string(),
        Value::Boolean(it) => it.value().to_string(),
        other => other.to_string(),
    }
}

/// Why the settings are not what the file says.
#[derive(Debug)]
pub enum Unread {
    /// The file is broken or from a newer launcher. It is left alone.
    Refused(String),
    /// The disk does not give it.
    Failed(io::Error),
}

/// The settings and their file.
#[derive(Debug)]
pub struct SettingsFile {
    path: PathBuf,
    document: DocumentMut,
    /// Saves nothing: the file could not be read, and a save would lose what is in it.
    is_shut: bool,
}

impl SettingsFile {
    /// Reads the file. Without one there are the defaults, and the first save makes it.
    pub fn load(path: PathBuf) -> (Self, Settings, Option<Unread>) {
        let shut = |path, why| {
            let file = Self {
                path,
                document: DocumentMut::new(),
                is_shut: true,
            };
            (file, Settings::default(), Some(why))
        };
        let content = match fs::read_to_string(&path) {
            Ok(content) => content,
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => return shut(path, Unread::Failed(error)),
        };
        let read = || {
            let content = sixm_layers::config::migrate(&content).map_err(|it| it.to_string())?;
            let settings = toml::from_str(&content).map_err(|it| it.to_string())?;
            let document = content
                .parse::<DocumentMut>()
                .map_err(|it| it.to_string())?;
            Ok((settings, document))
        };
        match read() {
            Ok((settings, document)) => {
                let file = Self {
                    path,
                    document,
                    is_shut: false,
                };
                (file, settings, None)
            }
            Err(why) => shut(path, Unread::Refused(why)),
        }
    }

    /// Writes the settings: into a file next to the old one, which then takes its place.
    pub fn save(&mut self, settings: &Settings) -> io::Result<()> {
        if self.is_shut {
            return Err(io::Error::other("the settings file was not read"));
        }
        if self.document.get("schema").is_none() {
            let schema = i64::from(sixm_layers::config::SCHEMA);
            put(&mut self.document, &["schema"], schema);
        }
        settings.write_into(&mut self.document);
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder)?;
        }
        let new = self.path.with_extension("toml.new");
        fs::write(&new, self.document.to_string())?;
        fs::rename(&new, &self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, content: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("sixm-launcher-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).expect("a folder");
        let path = folder.join("config.toml");
        fs::write(&path, content).expect("a file");
        path
    }

    const SHARED: &str = r#"# Edited by hand.
schema = 1
channel = 'beta'          # I like it rough

[log]
max_file_mb = 4

[ui]
enabled = true
max_fps = 144             # my screen
odd = { a = [1, 2,   3] }

[layer]
id = "larp"
root = 'C:\Games\larp'    # moved here in May
exe = 'bin\larp.exe'
fingerprint = "sha256:00"

[connect]
last = "play.example.net:30311"
"#;

    #[test]
    fn roundtrip_preserves_foreign_sections() {
        let path = file("roundtrip", SHARED);
        let (mut shared, mut settings, unread) = SettingsFile::load(path.clone());
        assert!(unread.is_none(), "{unread:?}");
        assert_eq!(settings.channel, Channel::Beta);
        let record = settings.layer_record().expect("a layer");
        assert_eq!(record.root, Path::new(r"C:\Games\larp"));
        assert_eq!(record.mods_folder, None);

        shared.save(&settings).expect("saved");
        let saved = fs::read_to_string(&path).expect("a file");
        for line in SHARED.lines() {
            assert!(saved.contains(line), "`{line}` is not in\n{saved}");
        }
        assert_eq!(SettingsFile::load(path.clone()).1, settings);

        settings.channel = Channel::Stable;
        settings.star(&"192.0.2.10".parse().expect("an address"));
        shared.save(&settings).expect("saved");
        let changed = fs::read_to_string(&path).expect("a file");
        let expected = saved
            .replace("channel = 'beta'  ", "channel = \"stable\"  ")
            .replace("servers = []", "servers = [\"192.0.2.10:30210\"]");
        assert_eq!(changed, expected, "two values and nothing else");
        assert_eq!(SettingsFile::load(path).1, settings);
    }

    #[test]
    fn the_first_save_makes_the_file() {
        let path = file("first", "");
        fs::remove_file(&path).expect("gone");
        let path = path.with_file_name("SixM").join("config.toml");
        let (mut new, mut settings, unread) = SettingsFile::load(path.clone());
        assert!(unread.is_none());
        assert_eq!(settings, Settings::default());
        settings.game.exe = PathBuf::from(r"D:\Games\GTA VI\game_scarlett_master.exe");
        new.save(&settings).expect("saved");
        let saved = fs::read_to_string(&path).expect("a file");
        assert!(saved.starts_with("schema = 1\n"), "{saved}");
        assert_eq!(SettingsFile::load(path).1, settings);
    }

    #[test]
    fn the_name_as_a_guest_is_written_beside_what_is_there() {
        let path = file("name", SHARED);
        let (mut shared, mut settings, _) = SettingsFile::load(path.clone());
        assert_eq!(settings.client.name, "");
        shared.save(&settings).expect("saved");
        let before = fs::read_to_string(&path).expect("a file");
        assert!(!before.contains("[client]"), "{before}");

        settings.client.name = "Ann".to_owned();
        shared.save(&settings).expect("saved");
        let saved = fs::read_to_string(&path).expect("a file");
        assert!(saved.contains("[client]\nname = \"Ann\""), "{saved}");
        for line in SHARED.lines() {
            assert!(saved.contains(line), "`{line}` is not in\n{saved}");
        }
        assert_eq!(SettingsFile::load(path.clone()).1, settings);

        settings.client.name.clear();
        shared.save(&settings).expect("saved");
        assert_eq!(SettingsFile::load(path).1, settings);
    }

    /// A folder is where the new file should go, which is as good as a folder without rights.
    #[test]
    fn unwritable_config_dir_reports_and_continues() {
        let path = file("unwritable", SHARED);
        let (mut shared, settings, _) = SettingsFile::load(path.clone());
        fs::create_dir(path.with_extension("toml.new")).expect("a folder in the way");
        assert!(shared.save(&settings).is_err());
        assert_eq!(fs::read_to_string(&path).expect("a file"), SHARED);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_never_written() {
        for (name, content) in [("broken", "channel = "), ("newer", "schema = 2\n")] {
            let path = file(name, content);
            let (mut shut, settings, unread) = SettingsFile::load(path.clone());
            assert!(matches!(unread, Some(Unread::Refused(_))), "{unread:?}");
            assert_eq!(settings, Settings::default());
            assert!(shut.save(&settings).is_err());
            assert_eq!(fs::read_to_string(path).expect("a file"), content);
        }
    }

    #[test]
    fn a_key_of_the_list_stays_as_long_as_its_server() {
        let path = file("keys", SHARED);
        let (mut shared, mut settings, _) = SettingsFile::load(path.clone());
        let target = |it: &str| it.parse::<ConnectTarget>().expect("an address");
        settings.learn(&target("192.0.2.1"), &[1; 32]);
        settings.learn(&target("[2001:db8::1]:7"), &[2; 32]);
        settings.visit(&target("192.0.2.1"));
        settings.learn(&target("[2001:db8::1]:7"), &[2; 32]);
        settings.star(&target("[2001:db8::1]:7"));
        shared.save(&settings).expect("saved");
        let (_, mut read, _) = SettingsFile::load(path);
        assert_eq!(read, settings);
        assert_eq!(read.key_of(&target("192.0.2.1:30210")), Some([1; 32]));
        assert_eq!(read.key_of(&target("192.0.2.1:7")), None);
        for number in 0..RECENT {
            read.visit(&target(&format!("host-{number}")));
        }
        assert_eq!(read.key_of(&target("192.0.2.1")), None);
        assert_eq!(read.key_of(&target("[2001:db8::1]:7")), Some([2; 32]));
    }

    #[test]
    fn a_server_is_in_the_list_once_and_the_newest_is_first() {
        let mut settings = Settings::default();
        for number in 0..20 {
            settings.visit(&format!("host-{number}").parse().expect("an address"));
        }
        settings.visit(&"host-15".parse().expect("an address"));
        let recent = &settings.connect.recent;
        assert_eq!(recent.len(), RECENT);
        assert_eq!(recent[0], settings.connect.last);
        assert!(recent[0].starts_with("host-15"));
        assert_eq!(recent.iter().filter(|it| *it == &recent[0]).count(), 1);

        settings.favorites.servers = vec!["host-1".to_owned(), "host-2".to_owned()];
        settings.star(&"HOST-1:30210".parse().expect("an address"));
        assert_eq!(settings.favorites.servers, ["host-2"]);
        settings.star(&"host-3".parse().expect("an address"));
        assert_eq!(settings.favorites.servers, ["host-2", "host-3:30210"]);
        assert!(settings.is_favorite(&"host-2".parse().expect("an address")));
    }
}
