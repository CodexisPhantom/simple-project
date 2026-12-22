//! `[[commands]]` declarations: name, argument schema and the restricted flag.

use std::collections::BTreeSet;

use sixm_security::Field;

use crate::error::{Error, Result};
use crate::manifest::event::{fields, pairs};
use crate::manifest::export::validate_decl_name;
use crate::manifest::schema::SchemaType;
use crate::manifest::table::{
    optional_array_tables, optional_bool, ordered_fields, reject_unknown_keys, required_string,
};

/// One declared console/chat command.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandDecl {
    /// Command name.
    pub name: String,
    /// Declared arguments, in the order they are typed.
    pub args: Vec<(String, SchemaType)>,
    /// Whether running it needs a `command.<name>` resource grant.
    pub restricted: bool,
}

impl CommandDecl {
    /// The arguments as `sixm-security` checks them, in their order.
    pub fn arg_fields(&self) -> Result<Vec<Field>> {
        fields(
            pairs(&self.args),
            || format!("command `{}`", self.name),
            "commands",
        )
    }
}

pub(super) fn parse_commands(table: &toml::Table) -> Result<Vec<CommandDecl>> {
    let raw_commands = optional_array_tables(table, "commands")?;
    if raw_commands.len() > super::MAX_COMMANDS {
        return Err(Error::Manifest {
            key: "commands".to_owned(),
            reason: format!(
                "{} declared commands exceed the {}-command manifest cap",
                raw_commands.len(),
                super::MAX_COMMANDS
            ),
        });
    }
    let mut commands = Vec::with_capacity(raw_commands.len());
    let mut names = BTreeSet::new();
    for (index, raw) in raw_commands.into_iter().enumerate() {
        let context = format!("commands[{index}]");
        let command = parse_command(raw, &context)?;
        if !names.insert(command.name.clone()) {
            return Err(Error::Manifest {
                key: "commands".to_owned(),
                reason: format!("{context}: duplicate command `{}`", command.name),
            });
        }
        commands.push(command);
    }
    Ok(commands)
}

fn parse_command(table: &toml::Table, context: &str) -> Result<CommandDecl> {
    reject_unknown_keys(table, &["name", "args", "restricted"], context)?;
    let name = required_string(table, "name")?.to_owned();
    validate_decl_name(&name, "command", context)?;
    let args = ordered_fields(table, "args", &format!("{context} `{name}`"))?;
    let restricted = optional_bool(table, "restricted", false)?;
    Ok(CommandDecl {
        name,
        args,
        restricted,
    })
}

#[cfg(test)]
mod tests {
    use crate::manifest::Manifest;

    fn base(extra: &str) -> String {
        format!("manifest_version = 1\nname = \"phone\"\nversion = \"1.0.0\"\n{extra}")
    }

    #[test]
    fn parses_restricted_default_false_and_enum_args() {
        let manifest = Manifest::parse(&base("[[commands]]\nname = \"phone\"\n")).unwrap();
        assert!(!manifest.commands[0].restricted);
        assert!(manifest.commands[0].args.is_empty());

        let manifest = Manifest::parse(&base(
            "[[commands]]\nname = \"phone\"\nrestricted = true\n\
             args = { sub = \"enum(dial,hangup)\" }\n",
        ))
        .unwrap();
        assert!(manifest.commands[0].restricted);
        assert_eq!(manifest.commands[0].args.len(), 1);
    }

    #[test]
    fn rejects_duplicate_and_unknown_key_with_key() {
        let err = Manifest::parse(&base(
            "[[commands]]\nname = \"phone\"\n[[commands]]\nname = \"phone\"\n",
        ))
        .unwrap_err();
        assert!(err.to_string().contains("commands"), "{err}");
        assert!(err.to_string().contains("duplicate"), "{err}");

        let err =
            Manifest::parse(&base("[[commands]]\nname = \"phone\"\nextra = true\n")).unwrap_err();
        assert!(err.to_string().contains("unknown key extra"), "{err}");
    }
}
