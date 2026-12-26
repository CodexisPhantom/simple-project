//! `cargo xtask licenses`: the license texts of everything that is linked into a program, in one file
//! that goes with every copy (`--check` compares it with what is committed).
//!
//! The file is committed: the launcher carries it in its program, and no package and no release has to
//! fetch the sources of the dependencies to make it. A change of `Cargo.lock` that changes it fails CI
//! until it is made again. A crate without a text of its own fails the command too.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};
use serde_json::Value;

const OUTPUT: &str = "THIRD_PARTY_LICENSES.txt";
const LINUX: &str = "x86_64-unknown-linux-gnu";
const WINDOWS: &str = "x86_64-pc-windows-msvc";
/// What we give to others, and the systems it is for.
const PROGRAMS: [(&str, &[&str]); 6] = [
    ("sixm-server", &[LINUX, WINDOWS]),
    ("sixm-client", &[WINDOWS]),
    ("sixm-client-pengvin", &[LINUX]),
    ("sixm-net-helper", &[LINUX]),
    ("sixm-launcher", &[LINUX, WINDOWS]),
    ("sixm-central", &[LINUX]),
];
/// Crates that only a build uses, and whose files are in a program all the same: the C++ of Luau, and
/// the controls and pictures of the window.
const CARRIED: [&str; 2] = ["luau0-src", "i-slint-compiler"];
/// What is in a program and is no crate.
const OTHERS: [(&str, &str); 5] = [
    (
        "the Rust standard library",
        "licenses/other/rust-standard-library.txt",
    ),
    (
        "ViceHook, code of which is in the client",
        "licenses/other/vicehook.txt",
    ),
    (
        "the names of natives of GTA VI NativeDB (CC BY 4.0)",
        "licenses/other/nativedb.txt",
    ),
    (
        "the Overpass font of the launcher",
        "apps/launcher/ui/fonts/OFL.txt",
    ),
    (
        "the mod interface of PengVIn, in the client for it",
        "licenses/other/pengvin-mod.txt",
    ),
];
/// For crates that ship no text: a folder for each repository, with what the repository has.
const UPSTREAM: &str = "licenses/upstream";

/// A crate of somebody else that is in a program.
struct Crate {
    name: String,
    version: String,
    license: String,
    /// Where its sources were unpacked.
    folder: PathBuf,
    /// The last part of the address of its repository.
    repository: String,
}

pub fn run(root: &Path, check: bool) -> Result<()> {
    let text = render(root, &crates(root)?)?;
    let file = root.join(OUTPUT);
    if check {
        let committed = fs::read_to_string(&file).unwrap_or_default();
        ensure!(
            committed.replace("\r\n", "\n") == text,
            "{OUTPUT} is out of date: run `cargo xtask licenses` and commit it"
        );
    } else {
        fs::write(&file, text).with_context(|| file.display().to_string())?;
    }
    Ok(())
}

fn cargo(root: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new(env!("CARGO"))
        .args(args)
        .arg("--locked")
        .current_dir(root)
        .output()
        .context("cargo does not start")?;
    ensure!(
        output.status.success(),
        "cargo {}: {}",
        args[0],
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}

/// The crates that are linked into one of the programs, or carried into it by a build.
fn crates(root: &Path) -> Result<Vec<Crate>> {
    let mut linked = BTreeSet::new();
    for (program, targets) in PROGRAMS {
        for target in targets {
            // Procedural macros and build scripts run while building, and are not in the program.
            let tree = cargo(
                root,
                &[
                    "tree",
                    "--package",
                    program,
                    "--target",
                    target,
                    "--edges",
                    "normal,no-proc-macro",
                    "--prefix",
                    "none",
                    "--format",
                    "{p}",
                ],
            )?;
            for line in tree.lines() {
                let mut words = line.split(' ');
                if let (Some(name), Some(version)) = (words.next(), words.next()) {
                    linked.insert((name.to_owned(), version.trim_start_matches('v').to_owned()));
                }
            }
        }
    }

    let metadata = cargo(root, &["metadata", "--format-version", "1"])?;
    let metadata: Value = serde_json::from_str(&metadata)?;
    let packages = metadata["packages"].as_array().context("no packages")?;
    let mut crates = Vec::new();
    let mut carried = BTreeSet::new();
    for package in packages {
        let field = |name: &str| package[name].as_str().unwrap_or_default().to_owned();
        let (name, version) = (field("name"), field("version"));
        let is_carried = CARRIED.contains(&name.as_str());
        // Our own crates have no source.
        if package["source"].is_null() || !(is_carried || linked.contains(&(name.clone(), version)))
        {
            continue;
        }
        if is_carried {
            carried.insert(name.clone());
        }
        let manifest = PathBuf::from(field("manifest_path"));
        let repository = field("repository");
        let repository = repository.trim_end_matches('/').trim_end_matches(".git");
        crates.push(Crate {
            name,
            version: field("version"),
            license: field("license"),
            folder: manifest.parent().context("no folder")?.to_owned(),
            repository: repository.rsplit('/').next().unwrap_or_default().to_owned(),
        });
    }
    ensure!(
        carried.len() == CARRIED.len(),
        "one of {CARRIED:?} is not in Cargo.lock any more: see what carries its files now"
    );
    crates.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    Ok(crates)
}

/// The files of a folder, and of the folders in it, that hold a license or a notice.
fn license_files(folder: &Path, in_licenses: bool, found: &mut Vec<PathBuf>) -> Result<()> {
    const NAMES: [&str; 6] = [
        "license",
        "licence",
        "copying",
        "copyright",
        "notice",
        "unlicense",
    ];
    for entry in fs::read_dir(folder).with_context(|| folder.display().to_string())? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let lower = name.to_ascii_lowercase();
        if entry.file_type()?.is_dir() {
            // What only tests use is in no program.
            if !["tests", "benches", "examples"].contains(&lower.as_str()) {
                license_files(&entry.path(), in_licenses || name == "LICENSES", found)?;
            }
        } else if (in_licenses || NAMES.iter().any(|it| lower.starts_with(it)))
            && !lower.ends_with(".rs")
            // Slint offers these too, and we use it under neither (ADR-0040).
            && !name.contains("GPL")
            && !name.contains("Slint-Software")
        {
            found.push(entry.path());
        }
    }
    found.sort();
    Ok(())
}

fn read(file: &Path) -> Result<String> {
    let bytes = fs::read(file).with_context(|| file.display().to_string())?;
    let text = String::from_utf8_lossy(&bytes)
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n");
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    Ok(lines.join("\n").trim_matches('\n').to_owned())
}

/// Each text once, with everything that it is the license of.
#[derive(Default)]
struct Texts(BTreeMap<String, (BTreeSet<String>, String)>);

impl Texts {
    fn add(&mut self, user: String, text: String) {
        // Two copies of one license often differ only in where the lines end.
        let key = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let entry = self.0.entry(key).or_insert((BTreeSet::new(), text));
        entry.0.insert(user);
    }
}

fn render(root: &Path, crates: &[Crate]) -> Result<String> {
    let mut texts = Texts::default();
    let mut missing = Vec::new();
    let mut upstream_used = BTreeSet::new();
    let mut list = String::new();
    for it in crates {
        let user = format!("{} {}", it.name, it.version);
        writeln!(list, "  {user}: {}", it.license)?;
        let mut files = Vec::new();
        license_files(&it.folder, false, &mut files)?;
        if files.is_empty() {
            let upstream = root.join(UPSTREAM).join(&it.repository);
            if !it.repository.is_empty() && upstream.is_dir() {
                license_files(&upstream, true, &mut files)?;
                upstream_used.insert(it.repository.clone());
            }
        }
        if files.is_empty() {
            missing.push(format!("{user} ({UPSTREAM}/{})", it.repository));
        }
        for file in files {
            texts.add(user.clone(), read(&file)?);
        }
    }
    ensure!(
        missing.is_empty(),
        "these crates have no license text. Put the one of their repository into the folder named:\n{}",
        missing.join("\n")
    );
    for entry in fs::read_dir(root.join(UPSTREAM))? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        ensure!(
            upstream_used.contains(&name),
            "{UPSTREAM}/{name} is for no crate any more: delete it"
        );
    }
    for (user, file) in OTHERS {
        texts.add(user.to_owned(), read(&root.join(file))?);
    }

    let mut texts: Vec<_> = texts.0.into_values().collect();
    texts.sort();
    let programs: Vec<&str> = PROGRAMS.iter().map(|it| it.0).collect();
    let mut out = format!(
        "Licenses of the software in SixM\n\n\
         SixM is under the PolyForm Noncommercial License 1.0.0, in the file LICENSE. Its programs\n\
         ({}) also contain the software below, each under its own\n\
         license. Slint is used under its Royalty-free License 2.0.\n\n\
         Made by `cargo xtask licenses`. Do not edit.\n\n\
         The crates, each with the licenses it offers. The source of one is at\n\
         https://crates.io/crates/<name>/<version>.\n\n{list}",
        programs.join(", ")
    );
    let rule = "=".repeat(100);
    for (users, text) in texts {
        let users: Vec<String> = users.into_iter().collect();
        write!(out, "\n{rule}\n{}\n{rule}\n\n{text}\n", users.join(", "))?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("sixm-licenses-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (path, text) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
            fs::write(path, text).expect("a file");
        }
        root
    }

    fn a_crate(root: &Path, name: &str, repository: &str) -> Crate {
        Crate {
            name: name.to_owned(),
            version: "1.0.0".to_owned(),
            license: "MIT".to_owned(),
            folder: root.join(name),
            repository: repository.to_owned(),
        }
    }

    fn others() -> Vec<(&'static str, &'static str)> {
        OTHERS
            .iter()
            .map(|(_, file)| (*file, "another license"))
            .collect()
    }

    #[test]
    fn a_text_is_there_once_and_names_all_that_use_it() {
        let mut files = others();
        files.extend([
            ("a/LICENSE-MIT", "Permission is\r\nhereby granted"),
            ("a/LICENSES/GPL-3.0-only.txt", "not this one"),
            ("a/tests/fonts/LICENSE.txt", "nor this one"),
            ("b/license.md", "Permission is hereby\ngranted"),
            ("b/license.rs", "// code"),
            ("c/src/lib.rs", ""),
            ("licenses/upstream/c-repo/MIT.txt", "the text of c"),
        ]);
        let root = folder("once", &files);

        let crates = [
            a_crate(&root, "a", ""),
            a_crate(&root, "b", ""),
            a_crate(&root, "c", "c-repo"),
        ];
        let out = render(&root, &crates).expect("every crate has a text");

        assert!(out.contains("\na 1.0.0, b 1.0.0\n"), "{out}");
        assert_eq!(out.matches("hereby").count(), 1, "{out}");
        assert!(out.contains("\nc 1.0.0\n") && out.contains("the text of c"));
        assert!(!out.contains("this one") && !out.contains("// code"));
        fs::remove_dir_all(root).expect("removed");
    }

    #[test]
    fn a_crate_without_a_text_and_a_folder_for_nothing_fail() {
        let mut files = others();
        files.extend([
            ("a/src/lib.rs", ""),
            ("licenses/upstream/gone/LICENSE", "x"),
        ]);
        let root = folder("missing", &files);

        let error = render(&root, &[a_crate(&root, "a", "nowhere")]).expect_err("no text");
        assert!(error.to_string().contains("a 1.0.0"), "{error}");
        let error = render(&root, &[]).expect_err("an unused folder");
        assert!(error.to_string().contains("gone"), "{error}");
        fs::remove_dir_all(root).expect("removed");
    }
}
