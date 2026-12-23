//! The version of the settings file, `config.toml` (launcher.md, "Data").
//!
//! The client, and the user with an editor, have settings in that file too. So a migration changes
//! the text where it has to, and leaves the rest as it is, comments included.

use std::borrow::Cow;

use serde::Deserialize;
use toml::Spanned;

use crate::{Error, Result};

/// The version of the file this launcher writes.
pub const SCHEMA: u32 = 1;

/// Of the file, what a migration has to know.
#[derive(Deserialize)]
struct Head {
    schema: Option<Spanned<u32>>,
}

/// `text` as a file of the version [`SCHEMA`].
///
/// A file without a version is a current one, as it is for the loader of `sixm-common`. One of a
/// later version is refused: what this launcher would write into it could be wrong there.
pub fn migrate(text: &str) -> Result<Cow<'_, str>> {
    let head: Head = toml::from_str(text).map_err(Error::ConfigFile)?;
    match head.schema {
        None => Ok(Cow::Borrowed(text)),
        Some(schema) => match *schema.get_ref() {
            SCHEMA => Ok(Cow::Borrowed(text)),
            // The sections are the same: a missing key has its default, and the first accepted
            // manifest writes the ones of `[updates]`.
            0 => {
                let mut migrated = text.to_owned();
                migrated.replace_range(schema.span(), &SCHEMA.to_string());
                Ok(Cow::Owned(migrated))
            }
            found => Err(Error::SchemaVersion {
                file: "settings",
                found,
                expected: SCHEMA,
            }),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REST: &str = "
channel = \"beta\"   # not the usual one

[connect]
last = \"play.example.net:30210\"

[ui]
schema = 0
scale = 1.25
";

    #[test]
    fn schema_bump_migrates() {
        let old = format!("# mine\nschema   =  0 # old{REST}");
        let migrated = migrate(&old).expect("migrated");
        assert_eq!(migrated, format!("# mine\nschema   =  1 # old{REST}"));

        let read: toml::Table = toml::from_str(&migrated).expect("readable");
        assert_eq!(read["schema"].as_integer(), Some(1));
        assert_eq!(read["channel"].as_str(), Some("beta"));
        let last = read["connect"]["last"].as_str();
        assert_eq!(last, Some("play.example.net:30210"));
        assert_eq!(migrate(&migrated).expect("current"), migrated);
    }

    #[test]
    fn a_file_without_a_version_stays_as_it_is() {
        for text in ["", REST] {
            assert!(matches!(migrate(text), Ok(Cow::Borrowed(same)) if same == text));
        }
    }

    #[test]
    fn what_cannot_be_migrated_is_refused() {
        let later = migrate("schema = 2").expect_err("a later version");
        assert!(matches!(later, Error::SchemaVersion { found: 2, .. }));
        for broken in ["schema = ", "schema = \"1\"", "schema = -1"] {
            let refused = migrate(broken).expect_err(broken);
            assert!(matches!(refused, Error::ConfigFile(_)), "{refused}");
        }
    }
}
