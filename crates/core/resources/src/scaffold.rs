//! `sixm new` and `sixm types`: a resource to begin with, and what an editor has to know of the API
//! and of the manifest (scripting.md §7.1, §7.8).

mod stub;

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::error::{Error, Result};
use crate::manifest::{Manifest, ResourceName};

/// Which files a new resource has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Template {
    /// A command, and an event from the server to the clients.
    #[default]
    Basic,
    /// Only a server side, which keeps a value.
    Server,
    /// A page over the game.
    Ui,
}

impl Template {
    /// Every one, with the name `sixm new --template` knows it by.
    pub const ALL: [(&'static str, Self); 3] = [
        ("basic", Self::Basic),
        ("server", Self::Server),
        ("ui", Self::Ui),
    ];

    /// The one with this name.
    pub fn parse(name: &str) -> Option<Self> {
        let found = Self::ALL.into_iter().find(|(known, _)| *known == name);
        found.map(|(_, template)| template)
    }

    /// Paths in the resource and what is there, with `$NAME` for the name of the resource.
    fn files(self) -> &'static [(&'static str, &'static str)] {
        macro_rules! files {
            ($folder:literal: $($file:literal),*) => {
                &[$(($file, include_str!(concat!("../templates/", $folder, "/", $file)))),*]
            };
        }
        match self {
            Self::Basic => files!("basic":
                "resource.toml", "client/main.lua", "server/main.lua", "tests/client_spec.lua",
                "tests/server_spec.lua"),
            Self::Server => files!("server":
                "resource.toml", "server/main.lua", "server/status.lua", "tests/server_spec.lua"),
            Self::Ui => files!("ui":
                "resource.toml", "client/main.lua", "server/main.lua", "ui/index.html",
                "ui/app.js", "tests/client_spec.lua", "tests/server_spec.lua"),
        }
    }
}

/// The definitions of the API, which `cargo xtask codegen` writes, and those of a test.
const DEFINITIONS: [(&str, &str); 3] = [
    (
        "sixm-server",
        include_str!("../../../../types/luau/sixm-server.d.luau"),
    ),
    (
        "sixm-client",
        include_str!("../../../../types/luau/sixm-client.d.luau"),
    ),
    (
        "sixm-test",
        include_str!("../../../../types/luau/sixm-test.d.luau"),
    ),
];
const LUAURC: &str = "{\n  \"languageMode\": \"strict\"\n}\n";
/// `sixm dev` keeps the things of its server there.
const GITIGNORE: &str = "/.sixm/\n";
const SETTINGS_FILE: &str = ".vscode/settings.json";

/// Writes a new resource into `root`, which must not exist yet or be empty.
pub fn scaffold(root: &Path, name: &ResourceName, template: Template) -> Result<()> {
    // Before anything is written: a page allows less in the name of its resource.
    let filled = |text: &str| text.replace("$NAME", name.as_str());
    let files = template.files().iter();
    let files: Vec<_> = files.map(|(path, text)| (*path, filled(text))).collect();
    let (_, manifest) = &files[0];
    let manifest = Manifest::parse(manifest)?;

    let is_taken = match fs::read_dir(root) {
        Ok(mut entries) => entries.next().is_some(),
        Err(error) if error.kind() == ErrorKind::NotFound => false,
        // A file, for example.
        Err(_) => true,
    };
    if is_taken {
        return Err(Error::Scaffold {
            path: root.to_owned(),
            reason: "it is there already, and not an empty folder".to_owned(),
        });
    }
    for (path, text) in files {
        write(root, path, &text)?;
    }
    write(root, ".gitignore", GITIGNORE)?;
    install_types(root, &manifest)
}

/// Writes the definition files for the editor into the resource in `root`, and names them in its
/// settings. Everything else in the settings stays.
pub fn install_types(root: &Path, manifest: &Manifest) -> Result<()> {
    let own = manifest.name.as_str();
    let mut definitions = Map::new();
    let events = stub::luau(manifest);
    for (name, text) in DEFINITIONS.into_iter().chain([(own, events.as_str())]) {
        let path = format!("types/luau/{name}.d.luau");
        write(root, &path, text)?;
        definitions.insert(format!("@{name}"), path.into());
    }
    if manifest.ui_page.is_some() {
        write(
            root,
            &format!("types/ui/{own}.d.ts"),
            &stub::typescript(manifest),
        )?;
    }
    if !root.join(".luaurc").exists() {
        write(root, ".luaurc", LUAURC)?;
    }
    let settings = root.join(SETTINGS_FILE);
    let old = match fs::read_to_string(&settings) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => "{}".to_owned(),
        Err(source) => {
            let path = settings;
            return Err(Error::ReadFile { path, source });
        }
    };
    let new = with_definitions(&old, definitions).ok_or_else(|| Error::Scaffold {
        path: settings,
        reason: "it is no plain JSON, so nothing was changed in it. It needs \
                 `luau-lsp.platform.type`: \"standard\", and the files of types/luau in \
                 `luau-lsp.types.definitionFiles`"
            .to_owned(),
    })?;
    if new != old {
        write(root, SETTINGS_FILE, &new)?;
    }
    Ok(())
}

/// The settings of an editor with these definition files in them. `None` when the old ones are not
/// understood: comments are allowed there, and nobody wants to lose them.
fn with_definitions(old: &str, definitions: Map<String, Value>) -> Option<String> {
    let before: Value = serde_json::from_str(old).ok()?;
    let mut settings = before.clone();
    let all = settings.as_object_mut()?;
    all.insert("luau-lsp.platform.type".to_owned(), json!("standard"));
    let of = |all: &mut Map<String, Value>, key: &str, more: Map<String, Value>| {
        let place = all.entry(key).or_insert_with(|| json!({}));
        // An older extension takes a list. Its successor does not.
        if !place.is_object() {
            *place = json!({});
        }
        place.as_object_mut()?.extend(more);
        Some(())
    };
    of(all, "luau-lsp.types.definitionFiles", definitions)?;
    let lua = Map::from_iter([("*.lua".to_owned(), json!("luau"))]);
    of(all, "files.associations", lua)?;
    if settings == before {
        return Some(old.to_owned());
    }
    Some(serde_json::to_string_pretty(&settings).ok()? + "\n")
}

fn write(root: &Path, path: &str, text: &str) -> Result<()> {
    let path = root.join(path);
    let folder = path.parent().unwrap_or(root);
    fs::create_dir_all(folder)
        .and_then(|()| fs::write(&path, text))
        .map_err(|error| Error::Scaffold {
            path,
            reason: error.to_string(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn definitions() -> Map<String, Value> {
        Map::from_iter([("@a".to_owned(), json!("types/luau/a.d.luau"))])
    }

    #[test]
    fn other_settings_stay() {
        let old = r#"{"editor.tabSize": 4, "files.associations": {"*.foo": "xml"}}"#;
        let new = with_definitions(old, definitions()).expect("JSON");
        let value: Value = serde_json::from_str(&new).expect("still JSON");
        assert_eq!(value["editor.tabSize"], 4);
        assert_eq!(value["files.associations"]["*.foo"], "xml");
        assert_eq!(value["files.associations"]["*.lua"], "luau");
        let files = &value["luau-lsp.types.definitionFiles"];
        assert_eq!(files["@a"], "types/luau/a.d.luau");
        assert_eq!(with_definitions(&new, definitions()), Some(new));
    }

    #[test]
    fn settings_with_comments_are_left_alone() {
        assert_eq!(with_definitions("{ // mine\n}", definitions()), None);
        assert_eq!(with_definitions("[]", definitions()), None);
    }
}
