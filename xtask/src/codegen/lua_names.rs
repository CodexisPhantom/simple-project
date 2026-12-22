//! Models for the hand-curated metadata under `wit/`: `lua-names.toml` and
//! `capabilities.toml`.
//!
//! Both files are `[interface.<name>]` tables of `function = "value"` lines, and the names have
//! `[type.<name>]` tables of `member = "value"` lines too. The parser keeps the source line of
//! every entry so validation failures can point at the exact line.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::Path;

use super::wit_model::Finding;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub value: String,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub struct NameMap {
    path: String,
    entries: BTreeMap<String, BTreeMap<String, Entry>>,
    members: BTreeMap<String, BTreeMap<String, Entry>>,
}

impl NameMap {
    pub fn parse(path: &str, text: &str) -> Result<Self, Finding> {
        let mut entries: BTreeMap<String, BTreeMap<String, Entry>> = BTreeMap::new();
        let mut members: BTreeMap<String, BTreeMap<String, Entry>> = BTreeMap::new();
        let mut section: Option<(bool, String)> = None;

        for (index, raw) in text.lines().enumerate() {
            let line_no = index + 1;
            let line = strip_inline_comment(raw).trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') {
                let inner = line
                    .strip_prefix('[')
                    .and_then(|rest| rest.strip_suffix(']'))
                    .ok_or_else(|| {
                        Finding::new(path, line_no, format!("malformed section header `{line}`"))
                    })?;
                let Some((kind, name)) = inner.split_once('.') else {
                    return Err(Finding::new(
                        path,
                        line_no,
                        format!(
                            "expected `[interface.<name>]` or `[type.<name>]`, got `[{inner}]`"
                        ),
                    ));
                };
                if !matches!(kind, "interface" | "type") || name.trim().is_empty() {
                    return Err(Finding::new(
                        path,
                        line_no,
                        format!(
                            "expected `[interface.<name>]` or `[type.<name>]`, got `[{inner}]`"
                        ),
                    ));
                }
                section = Some((kind == "type", name.trim().to_string()));
                continue;
            }

            let Some((key, value)) = line.split_once('=') else {
                return Err(Finding::new(
                    path,
                    line_no,
                    format!("expected `key = \"value\"`, got `{line}`"),
                ));
            };
            let Some((is_type, section_name)) = &section else {
                return Err(Finding::new(
                    path,
                    line_no,
                    "entry before any `[interface.<name>]` section",
                ));
            };
            let key = key.trim();
            if key.is_empty() {
                return Err(Finding::new(path, line_no, "empty key"));
            }
            let value = value.trim();
            let quoted = value
                .strip_prefix('"')
                .and_then(|rest| rest.strip_suffix('"'))
                .ok_or_else(|| {
                    Finding::new(
                        path,
                        line_no,
                        format!("value of `{key}` must be a quoted string"),
                    )
                })?;
            let entry = Entry {
                value: quoted.to_string(),
                line: line_no,
            };
            let table = if *is_type { &mut members } else { &mut entries };
            if table
                .entry(section_name.to_string())
                .or_default()
                .insert(key.to_string(), entry)
                .is_some()
            {
                return Err(Finding::new(
                    path,
                    line_no,
                    format!("duplicate entry for `{section_name}.{key}`"),
                ));
            }
        }

        Ok(Self {
            path: path.to_string(),
            entries,
            members,
        })
    }

    pub fn load(root: &Path, relative: &str) -> Result<Self, Finding> {
        let full = root.join(relative);
        let text = fs::read_to_string(&full)
            .map_err(|error| Finding::new(relative, 1, format!("reading {relative}: {error}")))?;
        Self::parse(relative, &text)
    }

    pub fn get(&self, interface: &str, function: &str) -> Option<&Entry> {
        self.entries
            .get(interface)
            .and_then(|functions| functions.get(function))
    }

    pub fn iter(&self) -> impl Iterator<Item = ((&str, &str), &Entry)> {
        self.entries.iter().flat_map(|(interface, functions)| {
            functions
                .iter()
                .map(move |(function, entry)| ((interface.as_str(), function.as_str()), entry))
        })
    }

    /// What a script calls a field, literal or arm of a type.
    pub fn member(&self, type_name: &str, member: &str) -> Option<&Entry> {
        self.members
            .get(type_name)
            .and_then(|members| members.get(member))
    }

    /// Every entry of the `[type.<name>]` tables.
    pub fn members(&self) -> impl Iterator<Item = ((&str, &str), &Entry)> {
        self.members.iter().flat_map(|(type_name, members)| {
            members
                .iter()
                .map(move |(member, entry)| ((type_name.as_str(), member.as_str()), entry))
        })
    }

    pub fn path(&self) -> &str {
        &self.path
    }
}

fn strip_inline_comment(line: &str) -> &str {
    let mut in_quotes = false;
    for (index, ch) in line.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '#' if !in_quotes => return &line[..index],
            _ => {}
        }
    }
    line
}

impl fmt::Display for Entry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} (line {})", self.value, self.line)
    }
}
