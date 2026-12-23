//! `[[ui_callbacks]]` declarations and the UI direction model (scripting.md §8).

use std::collections::{BTreeMap, BTreeSet};

use sixm_security::Field;

use crate::error::Result;
use crate::manifest::event::{fields, pairs};
use crate::manifest::export::RETURNED;
use crate::manifest::schema::SchemaType;
use crate::manifest::table::{
    invalid_key, optional_array_tables, optional_fields, optional_schema_type, reject_unknown_keys,
    required_string,
};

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

impl UiMessage {
    /// What it carries, as `sixm-security` checks it.
    pub fn param_fields(&self) -> Result<Vec<Field>> {
        fields(&self.fields, || self.what(), "ui_callbacks")
    }

    /// What a script answers, as `sixm-security` checks it: [`RETURNED`], or nothing.
    pub fn return_fields(&self) -> Result<Vec<Field>> {
        let returns = self.returns.iter();
        let returns: Vec<_> = returns
            .map(|ty| (RETURNED.to_owned(), ty.clone()))
            .collect();
        fields(pairs(&returns), || self.what(), "ui_callbacks")
    }

    fn what(&self) -> String {
        format!("ui callback `{}`", self.name)
    }
}

pub(super) fn parse_ui_callbacks(table: &toml::Table) -> Result<Vec<UiMessage>> {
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
        if !names.insert(name.to_owned()) {
            return Err(invalid_key(
                "ui_callbacks",
                format!("{context}: duplicate callback name `{name}`"),
            ));
        }
        let direction_text = required_string(raw, "direction")?;
        let direction = UiDirection::parse(direction_text).map_err(|reason| {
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
            name: name.to_owned(),
            direction,
            fields,
            returns,
        });
    }
    Ok(callbacks)
}
