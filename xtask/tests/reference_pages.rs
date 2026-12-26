//! The reference pages of the website (docs/guide/reference) name what the programs take.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn read(path: &str) -> String {
    let path = root().join(path);
    let text = fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path:?}: {error}"));
    text.replace("\r\n", "\n")
}

/// The text of the `USAGE` of a program.
fn usage(source: &str) -> String {
    let source = read(source);
    let (_, text) = source.split_once("USAGE: &str = \"").expect("a USAGE");
    let (text, _) = text.split_once("\";").expect("its end");
    // As Rust reads it: a `\` at the end of a line drops the break and the spaces after it.
    let mut lines = text.split("\\\n");
    let first = lines.next().unwrap_or_default().to_owned();
    let text = lines.fold(first, |text, line| text + line.trim_start());
    text.trim_end().to_owned()
}

#[test]
fn every_command_line_is_on_the_page_of_programs() {
    let page = read("docs/guide/reference/programs.md");
    for source in [
        "apps/server/src/args.rs",
        "apps/cli/src/args.rs",
        "apps/launcher/src/args.rs",
        "apps/services/src/main.rs",
    ] {
        let usage = usage(source);
        assert!(page.contains(&usage), "{source} takes:\n{usage}");
    }
}

/// Every `SIXM_…` name in a string of the Rust files below `folder`, without their tests.
fn variables(folder: &Path, found: &mut BTreeSet<String>) {
    for entry in fs::read_dir(folder).expect("a folder") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            if path.file_name().is_some_and(|it| it != "tests") {
                variables(&path, found);
            }
        } else if path.extension().is_some_and(|it| it == "rs") {
            let text = fs::read_to_string(&path).expect("a source file");
            let code = text.split("#[cfg(test)]").next().unwrap_or_default();
            for piece in code.split("\"SIXM_").skip(1) {
                let is_name =
                    |it: char| it.is_ascii_uppercase() || it.is_ascii_digit() || it == '_';
                let name: String = piece.chars().take_while(|&it| is_name(it)).collect();
                found.insert(format!("SIXM_{name}"));
            }
        }
    }
}

#[test]
fn every_environment_variable_is_on_its_page() {
    let page = read("docs/guide/reference/environment.md");
    let mut found = BTreeSet::new();
    variables(&root().join("apps"), &mut found);
    variables(&root().join("crates"), &mut found);
    assert!(found.contains("SIXM_LOG"), "{found:?}");
    for name in found {
        // Measurements and experiments are named by their first words.
        if name.starts_with("SIXM_BENCH_") || name.starts_with("SIXM_SPIKE") {
            continue;
        }
        assert!(
            page.contains(&format!("`{name}`")),
            "{name} is not on the page"
        );
    }
}

#[test]
fn every_table_of_server_toml_about_resources_is_on_the_settings_page() {
    let page = read("docs/guide/server/settings.md");
    let source = read("crates/core/resources/src/config/server_toml.rs");
    let (_, tables) = source.split_once("struct File {").expect("the file");
    let (tables, _) = tables.split_once("macro_rules!").expect("its end");
    let mut count = 0;
    for line in tables.lines() {
        let Some((name, _)) = line.trim().split_once(": ") else {
            continue;
        };
        // What the server reads itself has a test of its own, beside its defaults.
        if name.starts_with('_') {
            continue;
        }
        count += 1;
        let places = [
            format!("| `{name}` |"),
            format!("## [{name}"),
            format!("[convars.{name}]"),
        ];
        let listed = places.iter().any(|it| page.contains(it));
        assert!(listed, "`{name}` is not on the page");
    }
    assert!(count > 10, "{count}");
}

#[test]
fn every_default_port_is_on_the_page_of_ports() {
    let page = read("docs/guide/reference/ports.md");
    for (source, before) in [
        ("crates/core/proto/src/version.rs", "DEFAULT_PORT: u16 = "),
        ("apps/cli/src/args.rs", "u16) = ([127, 0, 0, 1], "),
        (
            "crates/core/central/src/config.rs",
            "DEFAULT_BIND_ADDR: &str = \"127.0.0.1:",
        ),
        ("ops/services/config.toml", "\nbind = \"[::]:"),
    ] {
        let text = read(source);
        let (_, after) = text.split_once(before).expect(before);
        let port: String = after.chars().take_while(char::is_ascii_digit).collect();
        assert!(!port.is_empty(), "{source}");
        assert!(
            page.contains(&format!("| {port} |")),
            "{source}: {port} is not on the page"
        );
    }
}
