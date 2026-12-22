//! TOML table helpers shared by the manifest field parsers.

use crate::error::{Error, Result};

pub(crate) fn invalid_key(key: &str, reason: impl Into<String>) -> Error {
    Error::Manifest {
        key: key.to_owned(),
        reason: reason.into(),
    }
}

pub(crate) fn reject_unknown_keys(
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

pub(crate) fn required_string<'a>(table: &'a toml::Table, key: &str) -> Result<&'a str> {
    match table.get(key) {
        Some(toml::Value::String(value)) => Ok(value.as_str()),
        Some(other) => Err(invalid_key(
            key,
            format!("expected a string, found {}", toml_type_name(other)),
        )),
        None => Err(invalid_key(key, "missing required key")),
    }
}

pub(crate) fn optional_string<'a>(table: &'a toml::Table, key: &str) -> Result<Option<&'a str>> {
    match table.get(key) {
        None => Ok(None),
        Some(toml::Value::String(value)) => Ok(Some(value.as_str())),
        Some(other) => Err(invalid_key(
            key,
            format!("expected a string, found {}", toml_type_name(other)),
        )),
    }
}

pub(crate) fn required_u32(table: &toml::Table, key: &str) -> Result<u32> {
    let value = table
        .get(key)
        .ok_or_else(|| invalid_key(key, "missing required key"))?;
    to_u32(value, key)
}

pub(crate) fn optional_u32(table: &toml::Table, key: &str) -> Result<Option<u32>> {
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

pub(crate) fn optional_float(table: &toml::Table, key: &str) -> Result<Option<f64>> {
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

pub(crate) fn optional_bool(table: &toml::Table, key: &str, default: bool) -> Result<bool> {
    match table.get(key) {
        None => Ok(default),
        Some(toml::Value::Boolean(value)) => Ok(*value),
        Some(other) => Err(invalid_key(
            key,
            format!("expected a boolean, found {}", toml_type_name(other)),
        )),
    }
}

pub(crate) fn optional_string_array<'a>(table: &'a toml::Table, key: &str) -> Result<Vec<&'a str>> {
    match table.get(key) {
        None => Ok(Vec::new()),
        Some(toml::Value::Array(items)) => {
            let mut values = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                match item {
                    toml::Value::String(value) => values.push(value.as_str()),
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

pub(crate) fn optional_table<'a>(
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

pub(crate) fn optional_array_tables<'a>(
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

pub(crate) fn optional_fields(
    table: &toml::Table,
    key: &str,
    context: &str,
) -> Result<std::collections::BTreeMap<String, crate::manifest::schema::SchemaType>> {
    Ok(ordered_fields(table, key, context)?.into_iter().collect())
}

/// The same, for what a caller gives by position: the order of the manifest counts.
pub(crate) fn ordered_fields(
    table: &toml::Table,
    key: &str,
    context: &str,
) -> Result<Vec<(String, crate::manifest::schema::SchemaType)>> {
    match table.get(key) {
        None => Ok(Vec::new()),
        Some(value) => crate::manifest::schema::parse_fields(value, key, context),
    }
}

pub(crate) fn optional_schema_type(
    table: &toml::Table,
    key: &str,
    context: &str,
) -> Result<Option<crate::manifest::schema::SchemaType>> {
    match table.get(key) {
        None => Ok(None),
        Some(toml::Value::String(declaration)) => {
            let ty = crate::manifest::schema::SchemaType::parse(declaration)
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
