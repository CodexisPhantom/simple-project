//! `[[exports]]` declarations: name, side, parameter schema and return type.

use std::collections::BTreeSet;

use sixm_security::Field;

use crate::error::{Error, Result};
use crate::manifest::event::{fields, pairs};
use crate::manifest::schema::SchemaType;
use crate::manifest::table::{
    optional_array_tables, optional_schema_type, ordered_fields, reject_unknown_keys,
    required_string,
};

/// Which side an export is registered on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Side {
    /// Registered in the server state.
    Server,
    /// Registered in a client state.
    Client,
}

impl Side {
    /// Parse a manifest side string.
    pub fn parse(value: &str) -> std::result::Result<Self, String> {
        match value {
            "server" => Ok(Self::Server),
            "client" => Ok(Self::Client),
            other => Err(format!(
                "unknown side `{other}`, expected `server` or `client`"
            )),
        }
    }

    /// The manifest spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::Client => "client",
        }
    }
}

/// One declared export.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportDecl {
    /// Export name, as called through `exports.<resource>.<name>`.
    pub name: String,
    /// Side on which the export is registered.
    pub side: Side,
    /// Declared parameters, in the order a caller gives them.
    pub params: Vec<(String, SchemaType)>,
    /// Declared return type, if the export returns a value.
    pub returns: Option<SchemaType>,
}

/// The name of the one field in the payload an export answers with.
pub const RETURNED: &str = "result";

impl ExportDecl {
    /// The parameters as `sixm-security` checks them, in their order.
    pub fn param_fields(&self) -> Result<Vec<Field>> {
        fields(
            pairs(&self.params),
            || format!("export `{}`", self.name),
            "exports",
        )
    }

    /// The payload it answers with, as `sixm-security` checks it: [`RETURNED`], or nothing.
    pub fn return_fields(&self) -> Result<Vec<Field>> {
        let returns = self.returns.iter();
        let returns: Vec<_> = returns
            .map(|ty| (RETURNED.to_owned(), ty.clone()))
            .collect();
        fields(
            pairs(&returns),
            || format!("export `{}`", self.name),
            "exports",
        )
    }
}

pub(super) fn parse_exports(table: &toml::Table) -> Result<Vec<ExportDecl>> {
    let raw_exports = optional_array_tables(table, "exports")?;
    if raw_exports.len() > super::MAX_EXPORTS {
        return Err(Error::Manifest {
            key: "exports".to_owned(),
            reason: format!(
                "{} declared exports exceed the {}-export manifest cap",
                raw_exports.len(),
                super::MAX_EXPORTS
            ),
        });
    }
    let mut exports = Vec::with_capacity(raw_exports.len());
    let mut names = BTreeSet::new();
    for (index, raw) in raw_exports.into_iter().enumerate() {
        let context = format!("exports[{index}]");
        let export = parse_export(raw, &context)?;
        if !names.insert((export.side, export.name.clone())) {
            return Err(Error::Manifest {
                key: "exports".to_owned(),
                reason: format!(
                    "{context}: duplicate {} export `{}`",
                    export.side.as_str(),
                    export.name
                ),
            });
        }
        exports.push(export);
    }
    Ok(exports)
}

fn parse_export(table: &toml::Table, context: &str) -> Result<ExportDecl> {
    reject_unknown_keys(table, &["name", "side", "params", "returns"], context)?;
    let name = required_string(table, "name")?.to_owned();
    validate_decl_name(&name, "export", context)?;
    let side_text = required_string(table, "side")?;
    let side = Side::parse(side_text).map_err(|reason| Error::Manifest {
        key: "exports".to_owned(),
        reason: format!("{context} `{name}`: {reason}"),
    })?;
    let params = ordered_fields(table, "params", &format!("{context} `{name}`"))?;
    let returns = optional_schema_type(table, "returns", &format!("{context} `{name}`"))?;
    Ok(ExportDecl {
        name,
        side,
        params,
        returns,
    })
}

/// Export, command and callback names are non-empty and bounded; the exact character set is the
/// runtime's to interpret, but control characters are never valid in a declared name.
pub(super) fn validate_decl_name(name: &str, kind: &str, context: &str) -> Result<()> {
    if name.is_empty() {
        return Err(Error::Manifest {
            key: format!("{kind}s"),
            reason: format!("{context}: {kind} name must not be empty"),
        });
    }
    if name.len() > 64 {
        return Err(Error::Manifest {
            key: format!("{kind}s"),
            reason: format!(
                "{context}: {kind} name `{name}` is {} bytes, over the 64-byte cap",
                name.len()
            ),
        });
    }
    if name.chars().any(char::is_whitespace) {
        return Err(Error::Manifest {
            key: format!("{kind}s"),
            reason: format!("{context}: {kind} name `{name}` contains whitespace"),
        });
    }
    if name.chars().any(char::is_control) {
        return Err(Error::Manifest {
            key: format!("{kind}s"),
            reason: format!("{context}: {kind} name `{name}` contains a control character"),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Side;
    use crate::manifest::Manifest;

    fn base(extra: &str) -> String {
        format!("manifest_version = 1\nname = \"phone\"\nversion = \"1.0.0\"\n{extra}")
    }

    #[test]
    fn parses_export_with_params_and_returns() {
        let manifest = Manifest::parse(&base(
            "[[exports]]\nname = \"getContactCount\"\nside = \"server\"\n\
             params = { player = \"player\" }\nreturns = \"u32:0..100000\"\n",
        ))
        .unwrap();
        let export = &manifest.exports[0];
        assert_eq!(export.name, "getContactCount");
        assert_eq!(export.side, Side::Server);
        assert_eq!(export.params.len(), 1);
        assert!(export.returns.is_some());
    }

    #[test]
    fn parameters_keep_the_order_of_the_manifest() {
        let manifest = Manifest::parse(&base(
            "[[exports]]\nname = \"pay\"\nside = \"server\"\n\
             params = { to = \"player\", amount = \"u32\", note = \"string:0..64\" }\n",
        ))
        .unwrap();
        let params = manifest.exports[0].params.iter();
        let names: Vec<_> = params.map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["to", "amount", "note"]);
    }

    #[test]
    fn rejects_bad_side_and_empty_name_with_key() {
        let err =
            Manifest::parse(&base("[[exports]]\nname = \"count\"\nside = \"both\"\n")).unwrap_err();
        assert!(err.to_string().contains("exports"), "{err}");
        assert!(err.to_string().contains("side"), "{err}");

        let err =
            Manifest::parse(&base("[[exports]]\nname = \"\"\nside = \"server\"\n")).unwrap_err();
        assert!(err.to_string().contains("exports"), "{err}");
        assert!(err.to_string().contains("name"), "{err}");
    }

    #[test]
    fn rejects_control_characters_in_declared_names() {
        for ch in ['\0', '\x07', '\x1b', '\x7f'] {
            let name = format!("bad{ch}name");
            let err = super::validate_decl_name(&name, "export", "exports[0]").unwrap_err();
            let message = err.to_string();
            assert!(message.contains("exports"), "{message}");
            assert!(message.contains("control character"), "{message}");
        }
        let err = super::validate_decl_name("bad name", "command", "commands[0]").unwrap_err();
        assert!(err.to_string().contains("whitespace"), "{err}");
    }

    #[test]
    fn rejects_duplicate_export_on_same_side_and_unknown_key() {
        let err = Manifest::parse(&base(
            "[[exports]]\nname = \"count\"\nside = \"server\"\n\
             [[exports]]\nname = \"count\"\nside = \"server\"\n",
        ))
        .unwrap_err();
        assert!(err.to_string().contains("exports"), "{err}");
        assert!(err.to_string().contains("duplicate"), "{err}");

        let err = Manifest::parse(&base(
            "[[exports]]\nname = \"count\"\nside = \"server\"\nreturns2 = \"u32\"\n",
        ))
        .unwrap_err();
        assert!(err.to_string().contains("unknown key returns2"), "{err}");
    }
}
