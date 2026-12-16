//! `resource.toml`: the declarative manifest model, parser and validation (scripting.md §8).
//!
//! The manifest is data, never code: parsing is a bounded TOML read followed by field-named
//! validation. Unknown keys are errors in every table (`deny_unknown_fields` semantics), every
//! declared path is canonical and relative, and every list and payload declaration is capped.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use camino::Utf8PathBuf;
use semver::Version;

use crate::error::{Error, Result};

pub mod command;
pub mod dependency;
pub mod event;
pub mod export;
pub mod limits;
pub mod schema;

pub use command::CommandDecl;
pub use dependency::DependencyReq;
pub use event::{Direction, EventDecl};
pub use export::{ExportDecl, Side};
pub use limits::Limits;
pub use schema::SchemaType;

/// The only `manifest_version` this build accepts.
pub const MANIFEST_VERSION: u32 = 1;
/// Maximum size of `resource.toml` in bytes (64 KiB, scripting.md §3).
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024;
/// Maximum entries in one script section (512, scripting.md §3).
pub const MAX_SCRIPT_ENTRIES: usize = 512;
/// Maximum declared events (256, scripting.md §3).
pub const MAX_EVENTS: usize = 256;
/// Maximum declared exports (128, scripting.md §3).
pub const MAX_EXPORTS: usize = 128;
/// Maximum declared commands (128, scripting.md §3).
pub const MAX_COMMANDS: usize = 128;
/// Maximum declared capabilities (32, scripting.md §3).
pub const MAX_CAPABILITIES: usize = 32;

/// The seventeen named capability spellings from `wit/capabilities.toml` (scripting.md §5).
///
/// The generated enum lands in `sixm-security::capability` with M6-019; until then the manifest
/// validates names against this list, and a unit test cross-checks the spellings against
/// `wit/capabilities.toml` so the two cannot drift.
pub const CAPABILITY_NAMES: [&str; 17] = [
    "convar.read",
    "convar.write",
    "game.native",
    "game.read",
    "game.spawn",
    "game.write",
    "kvp.read",
    "kvp.write",
    "net.trigger",
    "players.admin",
    "players.ban",
    "players.read",
    "resources.manage",
    "routing.bucket",
    "statebag.read",
    "statebag.write",
    "ui.page",
];

/// A validated resource name: `[a-z0-9][a-z0-9_-]{0,63}` (scripting.md §8).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ResourceName(String);

impl ResourceName {
    /// Parse and validate a resource name.
    pub fn parse(value: &str) -> Result<Self> {
        Self::checked(value).map_err(|reason| Error::Manifest {
            key: "name".to_owned(),
            reason,
        })
    }

    pub(crate) fn checked(value: &str) -> std::result::Result<Self, String> {
        let bytes = value.as_bytes();
        if bytes.is_empty() || bytes.len() > 64 {
            return Err(format!(
                "resource name `{value}` must be 1 to 64 bytes long"
            ));
        }
        let first = bytes[0];
        if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
            return Err(format!("resource name `{value}` must start with [a-z0-9]"));
        }
        if !bytes.iter().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_' || *byte == b'-'
        }) {
            return Err(format!(
                "resource name `{value}` must contain only [a-z0-9_-]"
            ));
        }
        Ok(Self(value.to_owned()))
    }

    /// The name as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ResourceName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl AsRef<str> for ResourceName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// One declared resource capability name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Capability(String);

impl Capability {
    /// Parse a capability name, rejecting names not in `wit/capabilities.toml`.
    pub fn parse(value: &str) -> Result<Self> {
        Self::checked(value).map_err(|reason| Error::Manifest {
            key: "capabilities".to_owned(),
            reason,
        })
    }

    pub(crate) fn checked(value: &str) -> std::result::Result<Self, String> {
        if CAPABILITY_NAMES.contains(&value) {
            Ok(Self(value.to_owned()))
        } else {
            Err(format!("unknown capability `{value}`"))
        }
    }

    /// The capability implied by a resource declaring `ui_page`.
    pub fn ui_page() -> Self {
        Self("ui.page".to_owned())
    }

    /// The capability name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Which way a UI message or callback crosses the bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiDirection {
    /// Script to page message (`SendNUIMessage`).
    ScriptToPage,
    /// Page to script callback (`RegisterNUICallback`).
    PageToScript,
}

impl UiDirection {
    /// Parse a manifest `direction` value.
    pub fn parse(value: &str) -> std::result::Result<Self, String> {
        match value {
            "script_to_page" => Ok(Self::ScriptToPage),
            "page_to_script" => Ok(Self::PageToScript),
            other => Err(format!(
                "unknown direction `{other}`, expected `script_to_page` or `page_to_script`"
            )),
        }
    }

    /// The manifest spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ScriptToPage => "script_to_page",
            Self::PageToScript => "page_to_script",
        }
    }
}

/// One declared UI message or callback schema (`[[ui_callbacks]]`).
#[derive(Debug, Clone, PartialEq)]
pub struct UiMessage {
    /// Message or callback name.
    pub name: String,
    /// Direction across the bridge.
    pub direction: UiDirection,
    /// Declared payload fields.
    pub fields: BTreeMap<String, SchemaType>,
    /// Declared return type for a page-to-script callback.
    pub returns: Option<SchemaType>,
}

/// The parsed and validated `resource.toml` model.
#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    /// Manifest schema version; must equal [`MANIFEST_VERSION`].
    pub manifest_version: u32,
    /// Resource name.
    pub name: ResourceName,
    /// Resource version (semver).
    pub version: Version,
    /// Author, empty when absent.
    pub author: String,
    /// Description, empty when absent.
    pub description: String,
    /// License, empty when absent.
    pub license: String,
    /// Scripts loaded into both sides, in order.
    pub shared_scripts: Vec<Utf8PathBuf>,
    /// Scripts loaded into the client state, in order.
    pub client_scripts: Vec<Utf8PathBuf>,
    /// Scripts loaded into the server state, in order.
    pub server_scripts: Vec<Utf8PathBuf>,
    /// Data/UI files readable through `LoadResourceFile`.
    pub files: Vec<Utf8PathBuf>,
    /// The resource's single UI page, if any.
    pub ui_page: Option<Utf8PathBuf>,
    /// Declared UI messages and callbacks.
    pub ui_callbacks: Vec<UiMessage>,
    /// Declared dependency requirements.
    pub dependencies: Vec<DependencyReq>,
    /// Declared capabilities; `ui.page` is inserted when `ui_page` is present.
    pub capabilities: BTreeSet<Capability>,
    /// Declared net events.
    pub events: Vec<EventDecl>,
    /// Declared exports.
    pub exports: Vec<ExportDecl>,
    /// Declared commands.
    pub commands: Vec<CommandDecl>,
    /// Per-resource limits.
    pub limits: Limits,
}

impl Manifest {
    /// Parse `resource.toml` text.
    pub fn parse(text: &str) -> Result<Self> {
        if text.len() > MAX_MANIFEST_BYTES {
            return Err(Error::ManifestTooLarge {
                size: text.len(),
                max: MAX_MANIFEST_BYTES,
            });
        }
        let table: toml::Table = toml::from_str(text).map_err(|error| Error::ManifestSyntax {
            message: error.to_string(),
        })?;
        parse_manifest_table(&table)
    }

    /// Parse raw `resource.toml` bytes, enforcing the manifest cap before UTF-8 decoding.
    pub fn parse_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(Error::ManifestTooLarge {
                size: bytes.len(),
                max: MAX_MANIFEST_BYTES,
            });
        }
        let text = std::str::from_utf8(bytes).map_err(|error| Error::ManifestSyntax {
            message: format!("resource.toml is not valid UTF-8: {error}"),
        })?;
        Self::parse(text)
    }

    /// Every relative path the manifest declares (scripts, files and UI page), deduplicated and
    /// sorted for deterministic package resolution.
    pub fn declared_paths(&self) -> Vec<&Utf8PathBuf> {
        let mut paths = BTreeSet::new();
        for path in self
            .shared_scripts
            .iter()
            .chain(&self.client_scripts)
            .chain(&self.server_scripts)
            .chain(&self.files)
        {
            paths.insert(path);
        }
        if let Some(page) = &self.ui_page {
            paths.insert(page);
        }
        paths.into_iter().collect()
    }
}

fn parse_manifest_table(table: &toml::Table) -> Result<Manifest> {
    reject_unknown_keys(
        table,
        &[
            "manifest_version",
            "name",
            "version",
            "author",
            "description",
            "license",
            "shared_scripts",
            "client_scripts",
            "server_scripts",
            "files",
            "ui_page",
            "ui_callbacks",
            "dependencies",
            "capabilities",
            "events",
            "exports",
            "commands",
            "limits",
        ],
        "manifest root",
    )?;

    let manifest_version = required_u32(table, "manifest_version")?;
    if manifest_version != MANIFEST_VERSION {
        return Err(invalid_key(
            "manifest_version",
            format!("unsupported manifest_version {manifest_version}, expected {MANIFEST_VERSION}"),
        ));
    }

    let name_text = required_string(table, "name")?;
    let name = ResourceName::checked(&name_text).map_err(|reason| invalid_key("name", reason))?;

    let version_text = required_string(table, "version")?;
    let version = Version::parse(&version_text).map_err(|error| {
        invalid_key(
            "version",
            format!("`{version_text}` is not a semver version: {error}"),
        )
    })?;

    let author = optional_string(table, "author")?.unwrap_or_default();
    let description = optional_string(table, "description")?.unwrap_or_default();
    let license = optional_string(table, "license")?.unwrap_or_default();

    let shared_scripts = parse_path_list(table, "shared_scripts", MAX_SCRIPT_ENTRIES)?;
    let client_scripts = parse_path_list(table, "client_scripts", MAX_SCRIPT_ENTRIES)?;
    let server_scripts = parse_path_list(table, "server_scripts", MAX_SCRIPT_ENTRIES)?;
    let files = parse_path_list(table, "files", usize::MAX)?;

    let ui_page = match optional_string(table, "ui_page")? {
        Some(path) => {
            validate_ui_page_name(&name)?;
            Some(parse_path_value("ui_page", &path)?)
        }
        None => None,
    };

    let ui_callbacks = parse_ui_callbacks(table)?;
    let dependencies = parse_dependencies(table)?;
    let capabilities = parse_capabilities(table, ui_page.is_some())?;
    let events = event::parse_events(table, &name)?;
    let exports = export::parse_exports(table)?;
    let commands = command::parse_commands(table)?;
    let limits = match optional_table(table, "limits", "limits")? {
        Some(raw) => limits::parse_limits(raw)?,
        None => Limits::default(),
    };

    Ok(Manifest {
        manifest_version,
        name,
        version,
        author,
        description,
        license,
        shared_scripts,
        client_scripts,
        server_scripts,
        files,
        ui_page,
        ui_callbacks,
        dependencies,
        capabilities,
        events,
        exports,
        commands,
        limits,
    })
}

fn validate_ui_page_name(name: &ResourceName) -> Result<()> {
    let value = name.as_str();
    let valid = (1..=63).contains(&value.len())
        && !value.starts_with('-')
        && !value.ends_with('-')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && value != "app";
    if !valid {
        return Err(invalid_key(
            "ui_page",
            format!(
                "resource name `{value}` must be a DNS host label ([a-z0-9-]{{1,63}}, no leading or trailing `-`, not `app`) when ui_page is declared"
            ),
        ));
    }
    Ok(())
}

fn parse_path_list(table: &toml::Table, key: &str, cap: usize) -> Result<Vec<Utf8PathBuf>> {
    let raw = optional_string_array(table, key)?;
    if raw.len() > cap {
        return Err(invalid_key(
            key,
            format!("{} entries exceed the {cap}-entry manifest cap", raw.len()),
        ));
    }
    raw.iter().map(|path| parse_path_value(key, path)).collect()
}

fn parse_path_value(key: &str, value: &str) -> Result<Utf8PathBuf> {
    crate::package::digest::canonicalize_path(value)
        .map_err(|reason| invalid_key(key, format!("path `{value}`: {reason}")))
}

fn parse_ui_callbacks(table: &toml::Table) -> Result<Vec<UiMessage>> {
    let raw_callbacks = optional_array_tables(table, "ui_callbacks")?;
    let mut callbacks = Vec::with_capacity(raw_callbacks.len());
    let mut names = BTreeSet::new();
    for (index, raw) in raw_callbacks.into_iter().enumerate() {
        let context = format!("ui_callbacks[{index}]");
        reject_unknown_keys(raw, &["name", "direction", "fields", "returns"], &context)?;
        let name = required_string(raw, "name")?;
        if name.is_empty() || name.len() > 64 {
            return Err(invalid_key(
                "ui_callbacks",
                format!("{context}: callback name must be 1 to 64 bytes long"),
            ));
        }
        if !name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'.' || byte == b'-'
        }) {
            return Err(invalid_key(
                "ui_callbacks",
                format!("{context}: callback name `{name}` must match [A-Za-z0-9_.-]{{1,64}}"),
            ));
        }
        if !names.insert(name.clone()) {
            return Err(invalid_key(
                "ui_callbacks",
                format!("{context}: duplicate callback name `{name}`"),
            ));
        }
        let direction_text = required_string(raw, "direction")?;
        let direction = UiDirection::parse(&direction_text).map_err(|reason| {
            invalid_key("ui_callbacks", format!("{context} `{name}`: {reason}"))
        })?;
        let fields = optional_fields(raw, "fields", &format!("{context} `{name}`"))?;
        let returns = optional_schema_type(raw, "returns", &format!("{context} `{name}`"))?;
        if direction == UiDirection::ScriptToPage && returns.is_some() {
            return Err(invalid_key(
                "ui_callbacks",
                format!("{context} `{name}`: script_to_page messages cannot declare returns"),
            ));
        }
        callbacks.push(UiMessage {
            name,
            direction,
            fields,
            returns,
        });
    }
    Ok(callbacks)
}

fn parse_dependencies(table: &toml::Table) -> Result<Vec<DependencyReq>> {
    let raw = optional_string_array(table, "dependencies")?;
    raw.iter().map(|spec| DependencyReq::parse(spec)).collect()
}

fn parse_capabilities(table: &toml::Table, has_ui_page: bool) -> Result<BTreeSet<Capability>> {
    let raw = optional_string_array(table, "capabilities")?;
    if raw.len() > MAX_CAPABILITIES {
        return Err(invalid_key(
            "capabilities",
            format!(
                "{} declared capabilities exceed the {MAX_CAPABILITIES}-capability manifest cap",
                raw.len()
            ),
        ));
    }
    let mut capabilities = BTreeSet::new();
    for value in raw {
        let capability =
            Capability::checked(&value).map_err(|reason| invalid_key("capabilities", reason))?;
        capabilities.insert(capability);
    }
    if has_ui_page {
        capabilities.insert(Capability::ui_page());
    }
    Ok(capabilities)
}

fn invalid_key(key: &str, reason: impl Into<String>) -> Error {
    Error::Manifest {
        key: key.to_owned(),
        reason: reason.into(),
    }
}

pub(super) fn reject_unknown_keys(
    table: &toml::Table,
    allowed: &[&str],
    context: &str,
) -> Result<()> {
    for key in table.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(Error::UnknownKey {
                key: key.clone(),
                reason: format!("not allowed in {context}"),
            });
        }
    }
    Ok(())
}

pub(super) fn required_string(table: &toml::Table, key: &str) -> Result<String> {
    match table.get(key) {
        Some(toml::Value::String(value)) => Ok(value.clone()),
        Some(other) => Err(invalid_key(
            key,
            format!("expected a string, found {}", toml_type_name(other)),
        )),
        None => Err(invalid_key(key, "missing required key")),
    }
}

pub(super) fn optional_string(table: &toml::Table, key: &str) -> Result<Option<String>> {
    match table.get(key) {
        None => Ok(None),
        Some(toml::Value::String(value)) => Ok(Some(value.clone())),
        Some(other) => Err(invalid_key(
            key,
            format!("expected a string, found {}", toml_type_name(other)),
        )),
    }
}

fn required_u32(table: &toml::Table, key: &str) -> Result<u32> {
    let value = table
        .get(key)
        .ok_or_else(|| invalid_key(key, "missing required key"))?;
    to_u32(value, key)
}

pub(super) fn optional_u32(table: &toml::Table, key: &str) -> Result<Option<u32>> {
    match table.get(key) {
        None => Ok(None),
        Some(value) => Ok(Some(to_u32(value, key)?)),
    }
}

fn to_u32(value: &toml::Value, key: &str) -> Result<u32> {
    match value {
        toml::Value::Integer(number) => u32::try_from(*number)
            .map_err(|_| invalid_key(key, format!("integer {number} is outside the u32 range"))),
        other => Err(invalid_key(
            key,
            format!("expected an integer, found {}", toml_type_name(other)),
        )),
    }
}

pub(super) fn optional_float(table: &toml::Table, key: &str) -> Result<Option<f64>> {
    match table.get(key) {
        None => Ok(None),
        Some(toml::Value::Float(number)) => Ok(Some(*number)),
        Some(toml::Value::Integer(number)) => Ok(Some(*number as f64)),
        Some(other) => Err(invalid_key(
            key,
            format!("expected a number, found {}", toml_type_name(other)),
        )),
    }
}

pub(super) fn optional_bool(table: &toml::Table, key: &str, default: bool) -> Result<bool> {
    match table.get(key) {
        None => Ok(default),
        Some(toml::Value::Boolean(value)) => Ok(*value),
        Some(other) => Err(invalid_key(
            key,
            format!("expected a boolean, found {}", toml_type_name(other)),
        )),
    }
}

pub(super) fn optional_string_array(table: &toml::Table, key: &str) -> Result<Vec<String>> {
    match table.get(key) {
        None => Ok(Vec::new()),
        Some(toml::Value::Array(items)) => {
            let mut values = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                match item {
                    toml::Value::String(value) => values.push(value.clone()),
                    other => {
                        return Err(invalid_key(
                            key,
                            format!(
                                "entry {index}: expected a string, found {}",
                                toml_type_name(other)
                            ),
                        ));
                    }
                }
            }
            Ok(values)
        }
        Some(other) => Err(invalid_key(
            key,
            format!(
                "expected an array of strings, found {}",
                toml_type_name(other)
            ),
        )),
    }
}

pub(super) fn optional_table<'a>(
    table: &'a toml::Table,
    key: &str,
    context: &str,
) -> Result<Option<&'a toml::Table>> {
    match table.get(key) {
        None => Ok(None),
        Some(toml::Value::Table(value)) => Ok(Some(value)),
        Some(other) => Err(invalid_key(
            key,
            format!(
                "{context}: expected a table, found {}",
                toml_type_name(other)
            ),
        )),
    }
}

pub(super) fn optional_array_tables<'a>(
    table: &'a toml::Table,
    key: &str,
) -> Result<Vec<&'a toml::Table>> {
    match table.get(key) {
        None => Ok(Vec::new()),
        Some(toml::Value::Array(items)) => {
            let mut tables = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                match item {
                    toml::Value::Table(value) => tables.push(value),
                    other => {
                        return Err(invalid_key(
                            key,
                            format!(
                                "entry {index}: expected a table, found {}",
                                toml_type_name(other)
                            ),
                        ));
                    }
                }
            }
            Ok(tables)
        }
        Some(other) => Err(invalid_key(
            key,
            format!(
                "expected an array of tables (`[[{key}]]`), found {}",
                toml_type_name(other)
            ),
        )),
    }
}

pub(super) fn optional_fields(
    table: &toml::Table,
    key: &str,
    context: &str,
) -> Result<BTreeMap<String, SchemaType>> {
    match table.get(key) {
        None => Ok(BTreeMap::new()),
        Some(value) => schema::parse_fields(value, key, context),
    }
}

pub(super) fn optional_schema_type(
    table: &toml::Table,
    key: &str,
    context: &str,
) -> Result<Option<SchemaType>> {
    match table.get(key) {
        None => Ok(None),
        Some(toml::Value::String(declaration)) => {
            let ty = SchemaType::parse(declaration)
                .map_err(|reason| invalid_key(key, format!("{context}: {reason}")))?;
            Ok(Some(ty))
        }
        Some(other) => Err(invalid_key(
            key,
            format!(
                "{context}: expected a schema type string, found {}",
                toml_type_name(other)
            ),
        )),
    }
}

fn toml_type_name(value: &toml::Value) -> &'static str {
    match value {
        toml::Value::String(_) => "string",
        toml::Value::Integer(_) => "integer",
        toml::Value::Float(_) => "float",
        toml::Value::Boolean(_) => "boolean",
        toml::Value::Datetime(_) => "datetime",
        toml::Value::Array(_) => "array",
        toml::Value::Table(_) => "table",
    }
}

#[cfg(test)]
mod tests;
