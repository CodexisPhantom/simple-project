//! The guide for people who write resources shows only what is in its examples, and they are right.

use std::path::{Path, PathBuf};
use std::process::Command;

fn docs() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs")
}

fn read(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{path:?}: {error}"));
    text.replace("\r\n", "\n")
}

/// The overview and the pages of the guide, each with its folder.
fn pages() -> Vec<(PathBuf, String)> {
    let guide = docs().join("guide");
    let mut paths = files(&guide.join("resources"));
    paths.sort();
    paths.insert(0, guide.join("resource-developer-guide.md"));
    let folder = |path: &Path| path.parent().expect("a folder").to_path_buf();
    paths
        .iter()
        .map(|path| (folder(path), read(path)))
        .collect()
}

/// All of it as one text.
fn guide() -> String {
    pages().into_iter().map(|(_, text)| text).collect()
}

/// Every file below `folder`.
fn files(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).expect("a folder");
    let paths = entries.map(|entry| entry.expect("an entry").path());
    let below = |path: PathBuf| match path.is_dir() {
        true => files(&path),
        false => vec![path],
    };
    paths.flat_map(below).collect()
}

/// The language and the text of each block of code.
fn blocks(text: &str) -> Vec<(String, String)> {
    let mut blocks = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if let Some(language) = line.strip_prefix("```") {
            let body: Vec<_> = lines.by_ref().take_while(|it| *it != "```").collect();
            blocks.push((language.to_owned(), body.join("\n")));
        }
    }
    blocks
}

fn sixm(folder: &Path, arguments: &[&str]) -> (Option<i32>, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_sixm"))
        .args(arguments)
        .current_dir(folder)
        .output()
        .expect("sixm runs");
    let said = [output.stdout, output.stderr].concat();
    let said = String::from_utf8_lossy(&said).replace("\r\n", "\n");
    (output.status.code(), said)
}

#[test]
fn each_block_is_a_part_of_an_example() {
    let examples: Vec<_> = files(&docs().join("guide/examples"));
    let examples: Vec<_> = examples.iter().map(|path| (path, read(path))).collect();
    let mut count = 0;
    for (info, text) in blocks(&guide()) {
        let (language, rest) = info.split_once(' ').unwrap_or((&info, ""));
        match language {
            "sh" | "powershell" | "text" | "mermaid" => continue,
            // What an operator writes is of no example: the reader of the server checks it.
            "toml" if text.starts_with("# server.toml\n") => {
                sixm_resources::parse_server_toml(&text).expect(&text);
                continue;
            }
            "lua" | "toml" | "js" => count += 1,
            other => panic!("nothing checks a block of {other}"),
        }
        // The name over a block is that of the file it is a part of.
        let title = rest
            .strip_prefix("title=\"")
            .and_then(|it| it.strip_suffix('"'));
        let is_shown = examples.iter().any(|(path, it)| {
            it.contains(&text) && title.is_none_or(|title| path.ends_with(title))
        });
        assert!(
            is_shown,
            "in no example, or not in the file it names ({info}):\n{text}"
        );
    }
    assert!(count > 10, "{count}");
}

#[test]
fn the_examples_are_linted_and_packed() {
    let folder = std::env::temp_dir().join(format!("sixm-guide-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    for name in ["phone", "helpdesk", "hello", "cookbook", "garage"] {
        let example = docs().join("guide/examples").join(name);
        let example = example.to_str().expect("UTF-8");
        let (code, said) = sixm(&folder, &["lint", example]);
        assert_eq!(code, Some(0), "{said}");
        assert!(said.contains(": 0 errors, 0 warnings"), "{said}");
        let archive = format!("{name}.sixm");
        let (code, said) = sixm(&folder, &["pack", example, "-o", &archive]);
        assert_eq!(code, Some(0), "{said}");
    }

    // The mistake the guide shows has the message it shows.
    let example = docs().join("guide/examples/phone");
    let wrong = folder.join("phone");
    for file in files(&example) {
        let copy = wrong.join(file.strip_prefix(&example).expect("below"));
        std::fs::create_dir_all(copy.parent().expect("a folder")).expect("a folder");
        std::fs::copy(file, copy).expect("copied");
    }
    let script = wrong.join("server/main.lua");
    let text = read(&script).replacen("(\"phone:receive\"", "(\"phone:recieve\"", 1);
    std::fs::write(script, text).expect("written");
    let (code, said) = sixm(&folder, &["lint", "phone"]);
    assert_eq!(code, Some(1), "{said}");
    let message = said.lines().next().expect("a finding");
    let shown = blocks(&guide());
    assert!(shown.iter().any(|(_, text)| text == message), "{message}");
    std::fs::remove_dir_all(&folder).expect("removed");
}

/// The headings of a document, as GitHub names them in a link.
fn anchors(text: &str) -> Vec<String> {
    let headings = text.lines().filter(|line| line.starts_with('#'));
    let anchor = |heading: &str| {
        let heading = heading.trim_start_matches('#').trim().to_lowercase();
        let kept = heading.chars().filter_map(|it| match it {
            ' ' => Some('-'),
            '-' | '_' => Some(it),
            _ => it.is_alphanumeric().then_some(it),
        });
        kept.collect()
    };
    headings.map(anchor).collect()
}

#[test]
fn each_link_leads_somewhere() {
    for (folder, page) in pages() {
        let targets = page.split("](").skip(1);
        let targets = targets.filter_map(|it| it.split(')').next());
        for target in targets.filter(|it| !it.starts_with("https://")) {
            let (path, anchor) = target.split_once('#').unwrap_or((target, ""));
            let file = folder.join(path);
            assert!(file.exists(), "{target}");
            if !anchor.is_empty() {
                let text = if path.is_empty() {
                    page.clone()
                } else {
                    read(&file)
                };
                assert!(anchors(&text).iter().any(|it| it == anchor), "{target}");
            }
        }
    }
}

#[test]
fn no_signature_of_the_reference_is_repeated() {
    let guide = guide();
    for file in files(&docs().join("api")) {
        for (_, text) in blocks(&read(&file)) {
            let signatures = text.lines().filter(|line| line.contains("): "));
            for signature in signatures {
                assert!(!guide.contains(signature.trim()), "{signature}");
            }
        }
    }
}
