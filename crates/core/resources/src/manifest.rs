//! `resource.toml`: the declarative manifest model, parser and validation (scripting.md §8).
//!
//! The manifest is data, never code: parsing is a bounded TOML read followed by field-named
//! validation. Unknown keys are errors in every table (`deny_unknown_fields` semantics), every
//! declared path is canonical and relative, and every list and payload declaration is capped.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use camino::{Utf8Path, Utf8PathBuf};
use semver::Version;
use sixm_security::capability::{self, CapabilitySet, Grant};

use crate::error::{Error, Result};
use crate::package::digest::{MANIFEST_ENTRY_PATH, canonicalize_path};

pub(crate) mod table;
mod ui;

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
pub use limits::{DEFAULT_THREADS, LimitCaps, Limits};
pub use schema::SchemaType;
pub use ui::{UiDirection, UiMessage};

use self::table::{
    invalid_key, optional_string, optional_string_array, optional_table, reject_unknown_keys,
    required_string, required_u32,
};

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

    /// The paths a client gets, which are all but those only the server runs.
    pub fn client_paths(&self) -> BTreeSet<&Utf8Path> {
        let scripts = self.shared_scripts.iter().chain(&self.client_scripts);
        let paths = scripts.chain(&self.files).chain(&self.ui_page);
        paths.map(Utf8PathBuf::as_path).collect()
    }

    /// The capabilities it declares that mean something on `side`. A restricted command is one, on
    /// the server, where all commands run.
    pub fn declared(&self, side: capability::Side) -> CapabilitySet {
        let is_restricted = |it: &&CommandDecl| it.restricted && side == capability::Side::Server;
        let commands = self.commands.iter().filter(is_restricted);
        let commands = commands.map(|command| Grant::Command(command.name.clone()));
        // A manifest has none of another name.
        let named = self.capabilities.iter();
        let named = named.filter_map(|name| capability::Capability::parse(name.as_str()).ok());
        let declared: CapabilitySet = named.map(Grant::Capability).chain(commands).collect();
        declared.on_side(side)
    }
}

const ROOT_KEYS: &[&str] = &[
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
];

fn parse_manifest_table(table: &toml::Table) -> Result<Manifest> {
    reject_unknown_keys(table, ROOT_KEYS, "manifest root")?;

    let (manifest_version, name, version) = parse_identity(table)?;
    let author = optional_string(table, "author")?.unwrap_or("").to_owned();
    let description = optional_string(table, "description")?
        .unwrap_or("")
        .to_owned();
    let license = optional_string(table, "license")?.unwrap_or("").to_owned();

    let shared_scripts = parse_path_list(table, "shared_scripts", MAX_SCRIPT_ENTRIES)?;
    let client_scripts = parse_path_list(table, "client_scripts", MAX_SCRIPT_ENTRIES)?;
    let server_scripts = parse_path_list(table, "server_scripts", MAX_SCRIPT_ENTRIES)?;
    let files = parse_path_list(table, "files", usize::MAX)?;
    let ui_page = parse_ui_page(table, &name)?;
    reject_case_variant_paths(
        &shared_scripts,
        &client_scripts,
        &server_scripts,
        &files,
        ui_page.as_ref(),
    )?;

    let ui_callbacks = ui::parse_ui_callbacks(table)?;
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

fn parse_identity(table: &toml::Table) -> Result<(u32, ResourceName, Version)> {
    let manifest_version = required_u32(table, "manifest_version")?;
    if manifest_version != MANIFEST_VERSION {
        return Err(invalid_key(
            "manifest_version",
            format!("unsupported manifest_version {manifest_version}, expected {MANIFEST_VERSION}"),
        ));
    }

    let name_text = required_string(table, "name")?;
    let name = ResourceName::checked(name_text).map_err(|reason| invalid_key("name", reason))?;

    let version_text = required_string(table, "version")?;
    let version = Version::parse(version_text).map_err(|error| {
        invalid_key(
            "version",
            format!("`{version_text}` is not a semver version: {error}"),
        )
    })?;
    Ok((manifest_version, name, version))
}

fn parse_ui_page(table: &toml::Table, name: &ResourceName) -> Result<Option<Utf8PathBuf>> {
    match optional_string(table, "ui_page")? {
        Some(path) => {
            validate_ui_page_name(name)?;
            Ok(Some(parse_path_value("ui_page", path)?))
        }
        None => Ok(None),
    }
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
    raw.into_iter()
        .map(|path| parse_path_value(key, path))
        .collect()
}

fn parse_path_value(key: &str, value: &str) -> Result<Utf8PathBuf> {
    let path = canonicalize_path(value)
        .map_err(|reason| invalid_key(key, format!("path `{value}`: {reason}")))?;
    if path.as_str().eq_ignore_ascii_case(MANIFEST_ENTRY_PATH) {
        return Err(invalid_key(
            key,
            format!(
                "path `{value}` is the manifest entry `{MANIFEST_ENTRY_PATH}` and cannot be declared as a package file"
            ),
        ));
    }
    Ok(path)
}

fn reject_case_variant_paths<'a>(
    shared_scripts: &'a [Utf8PathBuf],
    client_scripts: &'a [Utf8PathBuf],
    server_scripts: &'a [Utf8PathBuf],
    files: &'a [Utf8PathBuf],
    ui_page: Option<&'a Utf8PathBuf>,
) -> Result<()> {
    let sections: [(&'static str, &'a [Utf8PathBuf]); 4] = [
        ("shared_scripts", shared_scripts),
        ("client_scripts", client_scripts),
        ("server_scripts", server_scripts),
        ("files", files),
    ];
    let mut seen: BTreeMap<String, (&'static str, &'a str)> = BTreeMap::new();
    for (key, paths) in sections {
        for path in paths {
            check_case_variant(&mut seen, key, path.as_str())?;
        }
    }
    if let Some(page) = ui_page {
        check_case_variant(&mut seen, "ui_page", page.as_str())?;
    }
    Ok(())
}

fn check_case_variant<'a>(
    seen: &mut BTreeMap<String, (&'static str, &'a str)>,
    key: &'static str,
    path: &'a str,
) -> Result<()> {
    let folded = path.to_lowercase();
    match seen.get(&folded) {
        Some((previous_key, previous_path)) if *previous_path != path => Err(invalid_key(
            key,
            format!(
                "path `{path}` conflicts with `{previous_path}` in {previous_key}: package paths are case-insensitive"
            ),
        )),
        Some(_) => Ok(()),
        None => {
            seen.insert(folded, (key, path));
            Ok(())
        }
    }
}

fn parse_dependencies(table: &toml::Table) -> Result<Vec<DependencyReq>> {
    let raw = optional_string_array(table, "dependencies")?;
    raw.into_iter().map(DependencyReq::parse).collect()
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
            Capability::checked(value).map_err(|reason| invalid_key("capabilities", reason))?;
        capabilities.insert(capability);
    }
    if has_ui_page {
        capabilities.insert(Capability::ui_page());
    }
    Ok(capabilities)
}

#[cfg(test)]
mod tests;
